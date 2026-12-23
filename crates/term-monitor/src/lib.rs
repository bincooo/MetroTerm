//! Monitor panel crate: host telemetry domain, state, GPUI component and host contract.
//!
//! The panel entity owns the local sampler, remote monitor state, search/selection
//! and interval controls; application services (active tab/lease, visibility,
//! popovers, status and confirmation dialogs) are reached through [`Host`].

mod actions;
mod domain;
mod input;
mod remote;
mod state;
mod view;
mod view_widgets;

pub use domain::remote_domain;
pub use domain::remote_domain as remote_domain_api;
pub use domain::{
    DiskMountStat, HISTORY_CAPACITY, HostMonitorSampler, MonitorSnapshot, ProcessEntry,
    ProcessSignal, TelemetryHistory, matching_processes, process_command_line, send_process_signal,
};
pub use remote::RemoteMonitorState;
pub use state::State;
pub use term_core::monitor::RemoteProcessAction;
pub use view::PanelFocus;
pub use view_widgets::context_menu_rows;

use gpui::{App, Context, FocusHandle, Focusable, ScrollHandle, Window};
use std::ops::Range;
use std::rc::Rc;
use term_core::SharedSshLease;
use term_panel_api::PanelState;
use term_theme::MetroTheme;

/// Fixed slot after each process column label so a sort chevron appearing or
/// disappearing never shifts the title.
pub const MONITOR_SORT_SLOT_PX: f32 = 14.0;

/// Which host/session the monitor currently samples.
#[derive(Clone, Default)]
pub struct MonitorSource {
    pub workspace: usize,
    pub tab_id: Option<String>,
    pub remote: bool,
    pub local_allowed: bool,
    pub lease: Option<SharedSshLease>,
}

/// A process selected for a context action; the lease binds remote actions to
/// the exact SSH generation.
#[derive(Clone)]
pub struct MonitorProcessTarget {
    pub tab_id: String,
    pub workspace: usize,
    pub remote_lease: Option<SharedSshLease>,
    pub safe_actions: bool,
    pub pid: u32,
    pub start_ticks: u64,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonitorProcessAction {
    Terminate,
    Kill,
    CopyPid,
    CopyName,
    CopyCommand,
}

impl MonitorProcessAction {
    #[must_use]
    pub fn permitted(self, target: Option<&MonitorProcessTarget>) -> bool {
        matches!(self, Self::CopyPid | Self::CopyName)
            || target.is_some_and(|target| target.safe_actions)
    }
}

/// Minimal host contract the application implements for the Monitor panel.
pub trait Host {
    fn theme(&self, cx: &App) -> MetroTheme;
    fn is_locked(&self, cx: &App) -> bool;
    fn source(&self, cx: &App) -> MonitorSource;
    fn is_panel_visible(&self, cx: &App) -> bool;
    fn interval_popover_open(&self, cx: &App) -> bool;
    fn toggle_interval_popup(&self, window: &mut Window, cx: &mut App);
    fn process_popover_open(&self, cx: &App) -> bool;
    fn open_process_popup(&self, window: &mut Window, cx: &mut App);
    fn close_popovers(&self, cx: &mut App);
    fn set_status(&self, cx: &mut App, message: String);
    fn ask_process_signal(
        &self,
        target: MonitorProcessTarget,
        signal: domain::ProcessSignal,
        window: &mut Window,
        cx: &mut App,
    );
}

/// Standalone Monitor panel component. Owned by the application as a GPUI entity.
pub struct Panel {
    pub(crate) state: State,
    pub(crate) host: Rc<dyn Host>,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) scroll_handle: ScrollHandle,
    pub(crate) search_focused: bool,
    pub(crate) edit_anchor: usize,
    pub(crate) edit_cursor: usize,
    pub(crate) ime_marked: Option<Range<usize>>,
    pub(crate) edit_dragging: bool,
    /// Shared caret blink phase, advanced by the single global 530ms tick.
    pub(crate) caret_blink: term_ui::CaretBlink,
    pub(crate) text_viewport: std::cell::RefCell<term_ui::TextViewport>,
}

impl Panel {
    #[must_use]
    pub fn new(host: Rc<dyn Host>, cx: &mut Context<Self>) -> Self {
        Self {
            state: State::new(),
            host,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            search_focused: false,
            edit_anchor: 0,
            edit_cursor: 0,
            ime_marked: None,
            edit_dragging: false,
            caret_blink: term_ui::CaretBlink::new(),
            text_viewport: std::cell::RefCell::new(term_ui::TextViewport::default()),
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
    pub fn source(&self, cx: &App) -> MonitorSource {
        self.host.source(cx)
    }

    #[must_use]
    pub fn snapshot(&self) -> PanelState {
        self.state.snapshot()
    }

    #[must_use]
    pub fn interval_secs(&self) -> u64 {
        self.state.interval_secs
    }

    #[must_use]
    pub fn process_target(&self) -> Option<&MonitorProcessTarget> {
        self.state.process_target.as_ref()
    }

    #[must_use]
    pub fn process_pos(&self) -> (f32, f32) {
        self.state.process_pos
    }

    #[must_use]
    pub fn interval_bounds(&self) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.state.interval_bounds.get()
    }

    /// Copy the pending process signal confirmation request, if any.
    #[must_use]
    pub fn pending_signal(&self) -> Option<(MonitorProcessTarget, domain::ProcessSignal)> {
        self.state.pending_signal.clone()
    }

    pub fn clear_pending_signal(&mut self, cx: &mut Context<Self>) {
        self.state.pending_signal = None;
        cx.notify();
    }

    pub fn restore(&mut self, state: &PanelState) {
        self.state.restore(state);
        self.search_focused = false;
        self.edit_anchor = 0;
        self.edit_cursor = 0;
        self.ime_marked = None;
        self.caret_blink.reset();
    }

    #[must_use]
    pub fn search_focused(&self) -> bool {
        self.search_focused
    }

    /// An activity event (focus, click, typing, IME, programmatic rewrite):
    /// show the caret and restart the blink phase.
    pub(crate) fn reset_caret(&mut self) {
        self.caret_blink.reset();
    }

    /// One global-tick step; flips the blink phase only while the search field
    /// is active, so an idle panel never toggles. Called from the single
    /// 530ms tick in the application shell, never from a private timer.
    pub fn tick_caret(&mut self, cx: &mut Context<Self>) {
        if self.search_focused {
            self.caret_blink.tick();
            cx.notify();
        }
    }

    /// Whether the search caret should be painted: search field focused, active
    /// window, collapsed selection and a visible blink phase. Render-time
    /// focus facts are the source of truth, so a stale `search_focused` flag
    /// can never keep a caret on screen.
    #[must_use]
    pub fn caret_paintable(
        &self,
        focused: bool,
        window_active: bool,
        selection: Option<(usize, usize)>,
    ) -> bool {
        term_ui::caret_visible(
            self.search_focused && focused,
            window_active,
            selection,
            self.caret_blink.visible(),
        )
    }

    /// Selection highlight shows only while the field is focused in an active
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

    /// Drop stale search focus after the panel loses focus. Query text and
    /// selection data stay intact so refocusing restores them.
    pub fn clear_stale_field(&mut self) -> bool {
        if !self.search_focused {
            return false;
        }
        self.search_focused = false;
        true
    }

    /// Open the search field, focus it and place the caret at the end.
    pub fn activate_search(&mut self, cx: &mut Context<Self>) {
        self.state.search_open = true;
        self.search_focused = true;
        self.edit_cursor = self.state.query.len();
        self.edit_anchor = self.edit_cursor;
        self.ime_marked = None;
        self.reset_caret();
        cx.notify();
    }

    pub fn on_activated(&mut self, cx: &mut Context<Self>) {
        self.sync_source(cx);
        self.sample(cx);
        self.poll(cx);
        cx.notify();
    }

    /// Detect active-session changes and route them through `on_tab_changed`.
    pub fn sync_source(&mut self, cx: &mut Context<Self>) {
        let source = self.host.source(&*cx);
        let key = (source.workspace, source.tab_id.clone());
        if self.state.last_source.as_ref() != Some(&key) {
            self.state.last_source = Some(key);
            self.on_tab_changed(cx);
        }
    }

    pub fn on_tab_changed(&mut self, cx: &mut Context<Self>) {
        let source = self.host.source(&*cx);
        if self.state.remote.action.is_some()
            && (self.state.remote.tab_id.as_deref() != source.tab_id.as_deref()
                || self.state.remote.workspace != source.workspace)
        {
            self.host.set_status(
                cx,
                i18n("Remote process action interrupted; its outcome may be unknown.").to_string(),
            );
        }
        self.state
            .apply_source_change(source.workspace, source.tab_id.as_deref());
        cx.notify();
    }

    pub fn on_workspace_changed(&mut self, cx: &mut Context<Self>) {
        self.on_tab_changed(cx);
    }

    pub fn confirm_signal(&mut self, cx: &mut Context<Self>) {
        let Some((target, signal)) = self.state.pending_signal.take() else {
            return;
        };
        let source = self.host.source(&*cx);
        if !self.monitor_target_is_current(&source, &target) {
            self.host.set_status(
                cx,
                i18n("Process action cancelled because the active session changed.").to_string(),
            );
            cx.notify();
            return;
        }
        if target.remote_lease.is_some() {
            let action = if signal == domain::ProcessSignal::Kill {
                RemoteProcessAction::Kill
            } else {
                RemoteProcessAction::Terminate
            };
            self.request_remote_process_action(target, action, cx);
            cx.notify();
            return;
        }
        let label = if signal == domain::ProcessSignal::Kill {
            "SIGKILL"
        } else {
            "SIGTERM"
        };
        let message = match send_process_signal(target.pid, target.start_ticks, signal) {
            Ok(()) => i18n_args(
                "Sent {signal} to PID {pid}.",
                &[("signal", label), ("pid", &target.pid.to_string())],
            ),
            Err(err) => i18n_args("Process signal failed: {error}", &[("error", &err)]),
        };
        self.host.set_status(cx, message);
        cx.notify();
    }
}

impl Focusable for Panel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

use term_i18n::{i18n, i18n_args};

#[cfg(test)]
mod tests {
    use super::*;

    fn target(tab: &str, pid: u32) -> MonitorProcessTarget {
        MonitorProcessTarget {
            tab_id: tab.into(),
            workspace: 0,
            remote_lease: None,
            safe_actions: true,
            pid,
            start_ticks: 0,
            name: "x".into(),
        }
    }

    #[test]
    fn snapshot_round_trips_interval_and_query() {
        let mut state = State::new();
        state.interval_secs = 3;
        state.query = "ssh".into();
        state.sort_memory = true;
        let snapshot = state.snapshot();
        let mut restored = State::new();
        restored.restore(&snapshot);
        assert_eq!(restored.interval_secs, 3);
        assert_eq!(restored.query, "ssh");
        assert!(restored.sort_memory);
    }

    #[test]
    fn corrupt_snapshot_keeps_defaults() {
        let mut state = State::new();
        state.interval_secs = 2;
        let snapshot = PanelState::from_fragments(
            None,
            None,
            Some(serde_json::json!({ "interval_secs": "nope" })),
        );
        state.restore(&snapshot);
        assert_eq!(state.interval_secs, 2);
    }

    #[test]
    fn sampling_requires_visible_unpaused_panel_on_a_local_host() {
        let mut state = State::new();
        assert!(state.should_sample(true, true, true));
        assert!(!state.should_sample(false, true, true), "hidden panel");
        assert!(!state.should_sample(true, false, true), "hidden window");
        assert!(!state.should_sample(true, true, false), "remote session");
        state.sampler.paused = true;
        assert!(!state.should_sample(true, true, true), "paused panel");
    }

    #[test]
    fn source_change_resets_remote_state_and_selection() {
        let mut state = State::new();
        state.remote.tab_id = Some("a".into());
        state.remote.workspace = 0;
        state.selected_process = Some((1, 2));
        state.process_target = Some(target("a", 1));

        assert!(state.apply_source_change(0, Some("b")));
        assert_eq!(state.remote.tab_id, None);
        assert!(state.selected_process.is_none());
        assert!(state.process_target.is_none());

        assert!(!state.apply_source_change(0, Some("b")), "stable source");
    }

    #[test]
    fn pending_signal_is_taken_once() {
        let mut state = State::new();
        state.pending_signal = Some((target("a", 7), ProcessSignal::Kill));
        let taken = state.take_pending_signal();
        assert_eq!(
            taken.as_ref().map(|(t, s)| (t.pid, *s)),
            Some((7, ProcessSignal::Kill))
        );
        assert!(state.take_pending_signal().is_none());
    }

    #[derive(Default)]
    struct FakeHost {
        source: MonitorSource,
    }

    impl Host for FakeHost {
        fn theme(&self, _cx: &App) -> MetroTheme {
            MetroTheme::for_mode(term_theme::MetroThemeMode::Dark)
        }
        fn is_locked(&self, _cx: &App) -> bool {
            false
        }
        fn source(&self, _cx: &App) -> MonitorSource {
            self.source.clone()
        }
        fn is_panel_visible(&self, _cx: &App) -> bool {
            true
        }
        fn interval_popover_open(&self, _cx: &App) -> bool {
            false
        }
        fn toggle_interval_popup(&self, _window: &mut Window, _cx: &mut App) {}
        fn process_popover_open(&self, _cx: &App) -> bool {
            false
        }
        fn open_process_popup(&self, _window: &mut Window, _cx: &mut App) {}
        fn close_popovers(&self, _cx: &mut App) {}
        fn set_status(&self, _cx: &mut App, _message: String) {}
        fn ask_process_signal(
            &self,
            _target: MonitorProcessTarget,
            _signal: ProcessSignal,
            _window: &mut Window,
            _cx: &mut App,
        ) {
        }
    }

    #[test]
    fn fake_host_contract_and_target_identity() {
        let host = FakeHost {
            source: MonitorSource {
                workspace: 0,
                tab_id: Some("a".into()),
                remote: false,
                local_allowed: true,
                lease: None,
            },
        };
        let state = State::new();
        assert!(state.target_is_current(&host.source, &target("a", 3)));
        assert!(!state.target_is_current(&host.source, &target("b", 3)));
        let mut remote = host.source.clone();
        remote.local_allowed = false;
        assert!(!state.target_is_current(&remote, &target("a", 3)));
    }

    #[test]
    fn action_permissions_require_safe_target_unless_copy() {
        let target = target("tab", 1);
        assert!(MonitorProcessAction::CopyPid.permitted(None));
        assert!(!MonitorProcessAction::Kill.permitted(None));
        assert!(MonitorProcessAction::Kill.permitted(Some(&target)));
    }

    #[test]
    fn process_menu_rows_cover_every_action() {
        let actions: Vec<_> = context_menu_rows().into_iter().map(|r| r.3).collect();
        assert_eq!(
            actions,
            vec![
                MonitorProcessAction::Terminate,
                MonitorProcessAction::Kill,
                MonitorProcessAction::CopyPid,
                MonitorProcessAction::CopyName,
                MonitorProcessAction::CopyCommand,
            ]
        );
    }

    #[test]
    fn selection_highlight_follows_focus_and_window_activity() {
        assert_eq!(
            Panel::visible_selection(true, true, Some((0, 2))),
            Some((0, 2))
        );
        assert_eq!(Panel::visible_selection(false, true, Some((0, 2))), None);
        assert_eq!(Panel::visible_selection(true, false, Some((0, 2))), None);
        assert_eq!(Panel::visible_selection(true, true, None), None);
    }
}
