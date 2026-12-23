//! Sender panel crate: domain logic, state, GPUI component and host contract.
//!
//! The Sender panel owns its own state and renders as a standalone GPUI entity.
//! Application services (theme, tabs, session input leases, popovers, status)
//! are reached through the minimal [`Host`] trait implemented by the app.

mod domain;
mod input;
mod state;
mod view;

pub use domain::{
    CHAR_INTERVAL_MIN_MS, MAX_SENDER_BUFFER_BYTES, MAX_SENDER_CHUNK_BYTES, MAX_SENDER_CHUNKS,
    MAX_SENDER_TOTAL_BYTES, ScheduledChunk, SendGranularity, SendPlan, SenderError,
    SenderPanelState, SenderTargetMode,
};
pub use state::State;
pub use view::PanelFocus;

use gpui::{App, Context, FocusHandle, Focusable, ScrollHandle, SharedString, Window};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use term_i18n::i18n;
use term_panel_api::{PANEL_STATE_WORKSPACE, PanelState};
use term_theme::MetroTheme;

/// Summary of an open terminal tab exposed to the panel through [`Host`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabSummary {
    pub id: String,
    pub title: String,
    pub local: bool,
}

/// Input target resolved by the host for a dispatch plan.
pub trait SendTarget {
    fn is_current(&self) -> bool;
    fn try_send_raw(&self, bytes: Vec<u8>) -> bool;
}

/// Minimal host contract the application implements for the Sender panel.
pub trait Host {
    fn theme(&self, cx: &App) -> MetroTheme;
    fn mono_font_family(&self, cx: &App) -> SharedString;
    fn is_locked(&self, cx: &App) -> bool;
    fn tabs(&self, cx: &App) -> Vec<TabSummary>;
    fn active_tab_id(&self, cx: &App) -> Option<String>;
    fn active_tab_is_local(&self, cx: &App) -> bool;
    fn resolve_targets(&self, tab_ids: &[String], cx: &App) -> Option<Vec<Rc<dyn SendTarget>>>;
    fn set_status(&self, cx: &mut App, message: String);
    fn toggle_target_popover(&self, window: &mut Window, cx: &mut App);
    fn target_popover_open(&self, cx: &App) -> bool;
    fn close_popovers(&self, cx: &mut App);
    fn focus_terminal(&self, window: &mut Window, cx: &mut App);
    fn finish_background_run(&self, run_id: u64, cx: &mut App) -> bool;
}

/// Active editable field inside the Sender panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActiveField {
    None,
    Editor,
    Number(NumberField),
}

/// Numeric stepper fields owned by the Sender panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NumberField {
    Count,
    Interval,
}

impl NumberField {
    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::Count => "sender-count",
            Self::Interval => "sender-interval",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StepperHoverPart {
    Box,
    Up,
    Down,
}

#[derive(Clone, Debug)]
pub(crate) struct NumberDraft {
    pub field: NumberField,
    pub text: String,
    pub cursor: usize,
    pub anchor: usize,
}

impl NumberDraft {
    pub(crate) fn new(field: NumberField, text: String) -> Self {
        let cursor = text.len();
        Self {
            field,
            text,
            cursor,
            anchor: cursor,
        }
    }

    pub(crate) fn selection(&self) -> Range<usize> {
        let lo = self.anchor.min(self.cursor).min(self.text.len());
        let hi = self.anchor.max(self.cursor).min(self.text.len());
        lo..hi
    }

    pub(crate) fn move_cursor(&mut self, key: &str, shift: bool) {
        let next = match key {
            "left" | "arrowleft" => term_ui::previous_grapheme(&self.text, self.cursor),
            "right" | "arrowright" => term_ui::next_grapheme(&self.text, self.cursor),
            "home" => 0,
            "end" => self.text.len(),
            _ => self.cursor,
        };
        if !shift {
            self.anchor = next;
        }
        self.cursor = next;
    }

    pub(crate) fn edit(&mut self, action: &str, insert: Option<&str>, decimal: bool) {
        let range = self.selection();
        let lo = range.start;
        let hi = range.end;
        match action {
            "select-all" => {
                self.anchor = 0;
                self.cursor = self.text.len();
            }
            "delete" | "backspace" => {
                let delete = if lo != hi {
                    lo..hi
                } else if action == "backspace" {
                    term_ui::previous_grapheme(&self.text, self.cursor)..self.cursor
                } else {
                    self.cursor..term_ui::next_grapheme(&self.text, self.cursor)
                };
                self.text.replace_range(delete.clone(), "");
                self.cursor = delete.start;
                self.anchor = delete.start;
            }
            "insert" => {
                let Some(raw) = insert else { return };
                let filtered: String = raw
                    .chars()
                    .filter(|ch| {
                        if ch.is_ascii_digit() {
                            true
                        } else if *ch == '.' && decimal {
                            !self.text[..lo].contains('.') && !self.text[hi..].contains('.')
                        } else {
                            false
                        }
                    })
                    .collect();
                if filtered.is_empty() {
                    return;
                }
                self.text.replace_range(lo..hi, &filtered);
                self.cursor = lo + filtered.len();
                self.anchor = self.cursor;
            }
            _ => {}
        }
    }
}

/// Standalone Sender panel component. Owned by the application as a GPUI entity.
pub struct Panel {
    pub(crate) state: State,
    pub(crate) host: Rc<dyn Host>,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) scroll_handle: ScrollHandle,
    pub(crate) active_field: ActiveField,
    pub(crate) edit_anchor: usize,
    pub(crate) edit_dragging: bool,
    pub(crate) ime_marked: Option<Range<usize>>,
    pub(crate) ime_field: ActiveField,
    /// Shared caret blink phase, advanced by the single global 530ms tick.
    pub(crate) caret_blink: term_ui::CaretBlink,
    pub(crate) number_draft: Option<NumberDraft>,
    pub(crate) hovered_stepper: Option<(NumberField, StepperHoverPart)>,
    pub(crate) text_viewports: RefCell<HashMap<&'static str, term_ui::TextViewport>>,
}

impl Panel {
    #[must_use]
    pub fn new(host: Rc<dyn Host>, cx: &mut Context<Self>) -> Self {
        Self {
            state: State::new(),
            host,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            active_field: ActiveField::None,
            edit_anchor: 0,
            edit_dragging: false,
            ime_marked: None,
            ime_field: ActiveField::None,
            caret_blink: term_ui::CaretBlink::new(),
            number_draft: None,
            hovered_stepper: None,
            text_viewports: RefCell::new(HashMap::new()),
        }
    }

    #[must_use]
    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut State {
        &mut self.state
    }

    #[must_use]
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    #[must_use]
    pub fn scroll_handle(&self) -> ScrollHandle {
        self.scroll_handle.clone()
    }

    #[must_use]
    pub fn active_field(&self) -> ActiveField {
        self.active_field
    }

    #[must_use]
    pub fn has_active_input(&self) -> bool {
        self.active_field != ActiveField::None
    }

    /// An activity event (focus, click, typing, IME, programmatic rewrite):
    /// show the caret and restart the blink phase.
    pub(crate) fn reset_caret(&mut self) {
        self.caret_blink.reset();
    }

    /// One global-tick step; flips the blink phase only while an input field
    /// is active, so an idle panel never toggles. Called from the single
    /// 530ms tick in the application shell, never from a private timer.
    pub fn tick_caret(&mut self, cx: &mut Context<Self>) {
        if self.active_field != ActiveField::None {
            self.caret_blink.tick();
            cx.notify();
        }
    }

    /// Whether the caret of `field` should be painted: focused field, active
    /// window, collapsed selection and a visible blink phase. Render-time
    /// focus facts are the source of truth, so stale active-field flags can
    /// never keep a caret on screen.
    #[must_use]
    pub fn caret_paintable(
        &self,
        field: ActiveField,
        focused: bool,
        window_active: bool,
        selection: Option<(usize, usize)>,
    ) -> bool {
        term_ui::caret_visible(
            self.active_field == field && focused,
            window_active,
            selection,
            self.caret_blink.visible(),
        )
    }

    /// Selection highlight shows only while `field` is focused in an active
    /// window; the anchor/cursor data itself is always kept.
    #[must_use]
    pub fn visible_selection(
        field_focused: bool,
        window_active: bool,
        selection: Option<(usize, usize)>,
    ) -> Option<(usize, usize)> {
        (field_focused && window_active)
            .then_some(selection)
            .flatten()
    }

    /// Drop stale input focus after the panel loses focus. Text and selection
    /// data stay intact so refocusing restores them.
    pub fn clear_stale_field(&mut self) -> bool {
        if self.active_field == ActiveField::None {
            return false;
        }
        self.active_field = ActiveField::None;
        true
    }

    /// Stored editor selection, independent of the active field.
    #[must_use]
    pub fn edit_selection(&self, text: &str) -> (usize, usize) {
        term_ui::clamp_selection(text, self.edit_anchor, self.state.cursor)
    }

    /// Non-empty selection of the number draft for `field`, if any.
    #[must_use]
    pub fn number_selection(&self, field: NumberField) -> Option<(usize, usize)> {
        let draft = self
            .number_draft
            .as_ref()
            .filter(|draft| draft.field == field)?;
        let range = draft.selection();
        (range.start != range.end).then_some((range.start, range.end))
    }

    pub fn activate_editor(&mut self, cx: &mut Context<Self>) {
        self.commit_number_edit(cx);
        self.active_field = ActiveField::Editor;
        self.edit_anchor = self.state.cursor.min(self.state.buffer.len());
        self.ime_marked = None;
        self.reset_caret();
        cx.notify();
    }

    pub fn set_edit_selection(&mut self, anchor: usize, cursor: usize) {
        let len = self.state.buffer.len();
        let clamp = |n: usize| {
            let mut n = n.min(len);
            while !self.state.buffer.is_char_boundary(n) {
                n -= 1;
            }
            n
        };
        self.edit_anchor = clamp(anchor);
        self.state.cursor = clamp(cursor);
        self.reset_caret();
    }

    #[must_use]
    pub fn snapshot(&self) -> PanelState {
        self.state.snapshot()
    }

    #[must_use]
    pub fn is_running(&self) -> bool {
        self.state.is_running
    }

    #[must_use]
    pub fn buffer_len_and_newline(&self) -> (usize, bool) {
        (self.state.buffer.len(), self.state.buffer.ends_with('\n'))
    }

    #[must_use]
    pub fn target_bounds(&self) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.state.target_bounds.get()
    }

    /// Drop a closed or moved tab from the explicit target selection.
    pub fn remove_tab(&mut self, tab_id: &str, cx: &mut Context<Self>) {
        self.state.panel.selected_tab_ids.retain(|id| id != tab_id);
        cx.notify();
    }

    pub fn restore(&mut self, state: &PanelState) {
        self.state.restore(state);
        self.active_field = ActiveField::None;
        self.edit_anchor = self.state.cursor;
        self.edit_dragging = false;
        self.ime_marked = None;
        self.ime_field = ActiveField::None;
        self.number_draft = None;
        self.hovered_stepper = None;
        self.caret_blink.reset();
    }

    /// Stop the active run and report the cancellation.
    pub fn stop_run(&mut self, cx: &mut Context<Self>) {
        if self.state.is_running {
            self.state.stop_run();
            self.state.run_id = None;
            self.host.set_status(
                cx,
                i18n("Sender stopped; remaining input was cancelled.").to_string(),
            );
            cx.notify();
        }
    }

    /// Compile the current buffer/targets into a send plan and start sending.
    pub fn dispatch(&mut self, cx: &mut Context<Self>) {
        if self.host.is_locked(cx) {
            return;
        }
        self.commit_number_edit(cx);
        let active_id = self.host.active_tab_id(cx);
        let open_ids: Vec<String> = self.host.tabs(cx).into_iter().map(|tab| tab.id).collect();
        let plan = match self.state.build_plan(active_id.as_deref(), &open_ids) {
            Ok(plan) => plan,
            Err(error) => {
                self.host
                    .set_status(cx, i18n(&error.to_string()).to_string());
                cx.notify();
                return;
            }
        };
        let Some(targets) = self.host.resolve_targets(&plan.target_tab_ids, cx) else {
            self.host.set_status(
                cx,
                i18n("Sender needs all selected sessions to be connected.").to_string(),
            );
            cx.notify();
            return;
        };
        let token = self.state.start_run();
        let run_id = run_tokens::register_run(&token);
        self.state.run_id = Some(run_id);
        self.host
            .set_status(cx, i18n("Sender is running.").to_string());
        cx.notify();
        cx.spawn(async move |weak: gpui::WeakEntity<Self>, cx| {
            let start = Instant::now();
            let mut failed = false;
            let mut cancelled = false;
            'schedule: for chunk in plan.chunks {
                loop {
                    let remaining =
                        Duration::from_millis(chunk.delay_ms).saturating_sub(start.elapsed());
                    if remaining.is_zero() {
                        break;
                    }
                    cx.background_executor()
                        .timer(remaining.min(Duration::from_millis(50)))
                        .await;
                    if !token.load(Ordering::Acquire) {
                        break 'schedule;
                    }
                }
                let owned = weak
                    .read_with(cx, |panel, app| {
                        !panel.host.is_locked(app) && run_tokens::run_is_active(&token)
                    })
                    .unwrap_or(false);
                if !owned {
                    cancelled = true;
                    break;
                }
                if targets.iter().any(|target| !target.is_current()) {
                    failed = true;
                    break;
                }
                for target in &targets {
                    if !target.try_send_raw(chunk.bytes.clone()) {
                        failed = true;
                        break 'schedule;
                    }
                }
            }
            let _ = weak.update(cx, |panel, cx| {
                let active = panel.state.finish_run(&token);
                if active {
                    panel.state.run_id = None;
                }
                let finished = active
                    || run_tokens::run_id_for(&token)
                        .is_some_and(|run_id| panel.host.finish_background_run(run_id, cx));
                run_tokens::remove_run(&token);
                if finished {
                    panel.host.set_status(
                        cx,
                        i18n(if failed {
                            "Sender stopped: a target changed or its input queue is full."
                        } else if cancelled {
                            "Sender stopped; remaining input was cancelled."
                        } else {
                            "Sender finished."
                        })
                        .to_string(),
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Insert dropped file paths into the editor at the current selection.
    pub fn insert_paths(
        &mut self,
        paths: &gpui::ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.host.is_locked(cx) {
            return;
        }
        let windows_local = cfg!(windows) && self.host.active_tab_is_local(cx);
        let Ok(quoted) = term_util::path_drop::format_paths(paths.paths(), windows_local) else {
            self.host.set_status(
                cx,
                i18n("File paths could not be added to Sender.").to_string(),
            );
            cx.notify();
            return;
        };
        let quoted = quoted.trim_end_matches(' ');
        let (anchor, cursor) = if self.active_field == ActiveField::Editor {
            self.edit_selection(&self.state.buffer)
        } else {
            let end = self.state.buffer.len();
            (end, end)
        };
        let (lo, hi) = (anchor.min(cursor), anchor.max(cursor));
        if self
            .state
            .buffer
            .len()
            .saturating_sub(hi - lo)
            .saturating_add(quoted.len())
            > MAX_SENDER_BUFFER_BYTES
        {
            self.host.set_status(
                cx,
                i18n("Selection was not added: Sender limit is 1 MiB.").to_string(),
            );
            cx.notify();
            return;
        }
        self.state.buffer.replace_range(lo..hi, quoted);
        self.state.cursor = lo + quoted.len();
        self.edit_anchor = self.state.cursor;
        self.active_field = ActiveField::Editor;
        self.ime_marked = None;
        self.reset_caret();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Append selected terminal text or a snippet; returns false when over the
    /// 1 MiB Sender limit.
    pub fn append_selection(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        const MAX_SENDER_SELECTION_BYTES: usize = 1024 * 1024;
        let separator =
            usize::from(!self.state.buffer.is_empty() && !self.state.buffer.ends_with('\n'));
        if self
            .state
            .buffer
            .len()
            .saturating_add(separator)
            .saturating_add(text.len())
            > MAX_SENDER_SELECTION_BYTES
        {
            return false;
        }
        self.state.append_line(text);
        self.state.cursor = self.state.buffer.len();
        self.edit_anchor = self.state.cursor;
        self.reset_caret();
        cx.notify();
        true
    }

    pub fn set_target_mode(&mut self, mode: SenderTargetMode, cx: &mut Context<Self>) {
        self.state.target_mode = mode;
        cx.notify();
    }

    pub(crate) fn commit_number_edit(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.number_draft.take() else {
            return;
        };
        if let Ok(value) = draft.text.parse::<f64>() {
            if value.is_finite() && value >= 0.0 {
                match draft.field {
                    NumberField::Count => {
                        self.state.repeat_count = value.floor().clamp(1.0, 9999.0) as u32
                    }
                    NumberField::Interval => self.state.set_interval_input(value),
                }
            }
        }
        if matches!(self.active_field, ActiveField::Number(field) if field == draft.field) {
            self.active_field = ActiveField::None;
        }
        cx.notify();
    }

    pub fn start_number_edit(&mut self, field: NumberField, cx: &mut Context<Self>) {
        if self
            .number_draft
            .as_ref()
            .is_none_or(|draft| draft.field != field)
        {
            self.commit_number_edit(cx);
            let text = match field {
                NumberField::Count => self.state.repeat_count.to_string(),
                NumberField::Interval => self.state.interval_value_and_unit().0,
            };
            self.number_draft = Some(NumberDraft::new(field, text));
        }
        self.active_field = ActiveField::Number(field);
        self.reset_caret();
    }

    pub(crate) fn number_value_text(&self, field: NumberField) -> String {
        match field {
            NumberField::Count => self.state.repeat_count.to_string(),
            NumberField::Interval => self.state.interval_value_and_unit().0,
        }
    }

    pub(crate) fn number_display_parts(
        &self,
        field: NumberField,
        value: String,
        focused: bool,
    ) -> (String, String, Option<(usize, usize)>) {
        if focused {
            if let Some(draft) = self.number_draft.as_ref().filter(|d| d.field == field) {
                let cursor = draft.cursor.min(draft.text.len());
                let selection = draft.selection();
                return (
                    draft.text[..cursor].to_string(),
                    draft.text[cursor..].to_string(),
                    (!selection.is_empty()).then_some((selection.start, selection.end)),
                );
            }
        }
        (value, String::new(), None)
    }
}

impl Focusable for Panel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Cancellation tokens for active Sender runs, keyed by a serializable run id
/// stored in the workspace snapshot.
pub(crate) mod run_tokens {
    use super::*;
    thread_local! {
        static RUN_TOKENS: RefCell<HashMap<u64, Arc<AtomicBool>>> = RefCell::new(HashMap::new());
    }
    static NEXT_RUN_ID: AtomicU64 = AtomicU64::new(1);

    pub(crate) fn register_run(token: &Arc<AtomicBool>) -> u64 {
        RUN_TOKENS.with(|tokens| {
            let mut tokens = tokens.borrow_mut();
            tokens.retain(|_, token| token.load(Ordering::Acquire));
            let id = NEXT_RUN_ID.fetch_add(1, Ordering::Relaxed);
            tokens.insert(id, token.clone());
            id
        })
    }

    pub(crate) fn run_is_active(token: &Arc<AtomicBool>) -> bool {
        token.load(Ordering::Acquire)
            && RUN_TOKENS.with(|tokens| {
                tokens
                    .borrow()
                    .values()
                    .any(|registered| Arc::ptr_eq(registered, token))
            })
    }

    pub(crate) fn take_run_token(run_id: u64) -> Option<Arc<AtomicBool>> {
        RUN_TOKENS.with(|tokens| tokens.borrow().get(&run_id).cloned())
    }

    pub(crate) fn run_id_for(token: &Arc<AtomicBool>) -> Option<u64> {
        RUN_TOKENS.with(|tokens| {
            tokens
                .borrow()
                .iter()
                .find_map(|(id, registered)| Arc::ptr_eq(registered, token).then_some(*id))
        })
    }

    pub(crate) fn remove_run(token: &Arc<AtomicBool>) {
        RUN_TOKENS.with(|tokens| {
            tokens
                .borrow_mut()
                .retain(|_, registered| !Arc::ptr_eq(registered, token));
        });
    }
}

/// Mark an inactive workspace's Sender snapshot as finished when its run ends.
pub fn finish_run_in_state(state: &mut PanelState, run_id: u64) -> bool {
    let Some(mut workspace) = state
        .fragment(PANEL_STATE_WORKSPACE)
        .and_then(Value::as_object)
        .cloned()
    else {
        return false;
    };
    if workspace.get("run_id").and_then(Value::as_u64) != Some(run_id) {
        return false;
    }
    if let Some(sender) = workspace.get_mut("sender").and_then(Value::as_object_mut) {
        sender.insert("is_running".into(), Value::Bool(false));
    }
    workspace.insert("run_id".into(), Value::Null);
    state.set_fragment(PANEL_STATE_WORKSPACE, Value::Object(workspace));
    true
}

/// Whether a workspace snapshot records a running Sender.
#[must_use]
pub fn snapshot_is_running(state: &PanelState) -> bool {
    state
        .fragment(PANEL_STATE_WORKSPACE)
        .and_then(|workspace| workspace.get("sender"))
        .and_then(|sender| sender.get("is_running"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Test helper: set the running flag in a workspace snapshot.
pub fn set_snapshot_running(state: &mut PanelState, running: bool) {
    let Some(mut workspace) = state
        .fragment(PANEL_STATE_WORKSPACE)
        .and_then(Value::as_object)
        .cloned()
    else {
        return;
    };
    if let Some(sender) = workspace.get_mut("sender").and_then(Value::as_object_mut) {
        sender.insert("is_running".into(), Value::Bool(running));
    } else {
        let mut sender = serde_json::Map::new();
        sender.insert("is_running".into(), Value::Bool(running));
        workspace.insert("sender".into(), Value::Object(sender));
    }
    state.set_fragment(PANEL_STATE_WORKSPACE, Value::Object(workspace));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[derive(Default)]
    struct FakeHost {
        statuses: RefCell<Vec<String>>,
        locked: Cell<bool>,
        tabs: RefCell<Vec<TabSummary>>,
        active: RefCell<Option<String>>,
        finished_background: Cell<Option<u64>>,
    }

    impl Host for FakeHost {
        fn theme(&self, _cx: &App) -> MetroTheme {
            MetroTheme::for_mode(term_theme::MetroThemeMode::Dark)
        }
        fn mono_font_family(&self, _cx: &App) -> SharedString {
            SharedString::from("Test Mono")
        }
        fn is_locked(&self, _cx: &App) -> bool {
            self.locked.get()
        }
        fn tabs(&self, _cx: &App) -> Vec<TabSummary> {
            self.tabs.borrow().clone()
        }
        fn active_tab_id(&self, _cx: &App) -> Option<String> {
            self.active.borrow().clone()
        }
        fn active_tab_is_local(&self, _cx: &App) -> bool {
            self.tabs
                .borrow()
                .iter()
                .any(|tab| tab.local && self.active.borrow().as_deref() == Some(tab.id.as_str()))
        }
        fn resolve_targets(
            &self,
            _tab_ids: &[String],
            _cx: &App,
        ) -> Option<Vec<Rc<dyn SendTarget>>> {
            Some(Vec::new())
        }
        fn set_status(&self, _cx: &mut App, message: String) {
            self.statuses.borrow_mut().push(message);
        }
        fn toggle_target_popover(&self, _window: &mut Window, _cx: &mut App) {}
        fn target_popover_open(&self, _cx: &App) -> bool {
            false
        }
        fn close_popovers(&self, _cx: &mut App) {}
        fn focus_terminal(&self, _window: &mut Window, _cx: &mut App) {}
        fn finish_background_run(&self, run_id: u64, _cx: &mut App) -> bool {
            self.finished_background.set(Some(run_id));
            true
        }
    }

    #[test]
    fn selection_highlight_requires_focus_and_an_active_window() {
        let selection = Some((1, 4));
        assert_eq!(
            Panel::visible_selection(true, true, selection),
            selection,
            "focused field in an active window keeps its highlight"
        );
        assert_eq!(
            Panel::visible_selection(false, true, selection),
            None,
            "blurred field hides the highlight"
        );
        assert_eq!(
            Panel::visible_selection(true, false, selection),
            None,
            "an inactive window hides the highlight"
        );
        assert_eq!(Panel::visible_selection(false, false, selection), None);
        assert_eq!(Panel::visible_selection(true, true, None), None);
    }

    #[test]
    fn state_round_trips_buffer_controls_cursor_and_targets() {
        let mut state = State::new();
        state.buffer = "printf hi".into();
        state.cursor = 4;
        state.repeat_count = 3;
        state.granularity = SendGranularity::Char;
        state.target_mode = SenderTargetMode::Select;
        state.selected_tab_ids = vec!["tab-a".into()];
        let snapshot = state.snapshot();
        let mut restored = State::new();
        restored.restore(&snapshot);
        assert_eq!(restored.buffer, "printf hi");
        assert_eq!(restored.cursor, 4);
        assert_eq!(restored.repeat_count, 3);
        assert_eq!(restored.granularity, SendGranularity::Char);
        assert_eq!(restored.target_mode, SenderTargetMode::Select);
        assert_eq!(restored.selected_tab_ids, vec!["tab-a".to_string()]);
    }

    #[test]
    fn null_state_resets_workspace_state() {
        let mut state = State::new();
        state.buffer = "x".into();
        state.cursor = 1;
        state.restore(&PanelState::default());
        assert!(state.buffer.is_empty());
        assert_eq!(state.cursor, 0);
        assert!(!state.is_running);
    }

    #[test]
    fn running_snapshot_restores_attached_run_token() {
        let mut state = State::new();
        let token = state.start_run();
        let run_id = run_tokens::register_run(&token);
        state.run_id = Some(run_id);
        let snapshot = state.snapshot();
        assert!(snapshot_is_running(&snapshot));
        let mut restored = State::new();
        restored.restore(&snapshot);
        assert!(restored.is_running);
        assert!(restored.owns_run(&token));
        assert_eq!(restored.run_id, Some(run_id));
        run_tokens::remove_run(&token);
    }

    #[test]
    fn malformed_snapshot_falls_back_to_defaults() {
        let mut state = State::new();
        let bad = PanelState::from_fragments(
            Some(serde_json::json!({"sender": "not-a-state", "cursor": "bad"})),
            None,
            None,
        );
        state.restore(&bad);
        assert!(state.buffer.is_empty());
        assert_eq!(state.cursor, 0);
    }

    #[test]
    fn inactive_workspace_snapshot_can_be_marked_finished() {
        let mut state = State::new();
        let token = state.start_run();
        let run_id = run_tokens::register_run(&token);
        state.run_id = Some(run_id);
        let mut snapshot = state.snapshot();
        assert!(finish_run_in_state(&mut snapshot, run_id));
        assert!(!snapshot_is_running(&snapshot));
        assert!(!finish_run_in_state(&mut snapshot, run_id));
        run_tokens::remove_run(&token);
    }

    #[test]
    fn fake_host_exposes_minimal_contract() {
        let host = FakeHost::default();
        host.tabs.borrow_mut().push(TabSummary {
            id: "tab-1".into(),
            title: "Local".into(),
            local: true,
        });
        *host.active.borrow_mut() = Some("tab-1".into());
        let _: &dyn Host = &host;
    }
}
