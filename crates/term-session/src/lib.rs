//! Session panel crate: open-session list state, GPUI component and host contract.
//!
//! The panel entity owns the list filter, selection/context anchor and scrolling;
//! terminal tabs remain application-owned shared state reached through [`Host`].

mod input;
mod view;

pub use view::{PanelFocus, SessionDrag, context_menu_rows};

use gpui::{AnyElement, App, Context, FocusHandle, Focusable, ScrollHandle, Window};
use serde_json::Value;
use std::ops::Range;
use std::rc::Rc;
use term_panel_api::{PANEL_STATE_WORKSPACE, PanelState};
use term_theme::{MetroTheme, UiTokens};

/// Display data for one open terminal tab.
#[derive(Clone, Debug)]
pub struct SessionTabView {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub folder_chain: Vec<String>,
    pub transport: SessionTabKind,
    pub alive: bool,
    pub status_label: String,
    pub agent: Option<SessionAgentView>,
}

/// Transport kind used to pick the row icon and accent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionTabKind {
    Local,
    Ssh,
    Telnet,
    RawTcp,
    Serial,
}

/// Agent badge shown on the second row.
#[derive(Clone, Debug)]
pub struct SessionAgentView {
    pub name: String,
    pub state: String,
    pub label: String,
}

/// Minimal host contract the application implements for the Session panel.
pub trait Host {
    fn theme(&self, cx: &App) -> MetroTheme;
    fn active_tab_id(&self, cx: &App) -> Option<String>;
    fn tabs(&self, cx: &App) -> Vec<SessionTabView>;
    fn activate_tab(&self, id: &str, cx: &mut App);
    fn reorder_tab(&self, dragged: &str, before: &str, cx: &mut App);
    fn open_context_popup(&self, window: &mut Window, cx: &mut App);
    fn close_popovers(&self, cx: &mut App);
    fn handle_tab_action(&self, id: &str, action: usize, window: &mut Window, cx: &mut App);
    fn focus_active_terminal(&self, window: &mut Window, cx: &mut App);
    fn render_agent_indicator(
        &self,
        idx: usize,
        state: &str,
        ui: &UiTokens,
        cx: &mut App,
    ) -> AnyElement;
}

/// Session panel state. Owned by the [`Panel`] entity.
pub struct State {
    pub filter: String,
    pub context_target: Option<String>,
    pub context_pos: (f32, f32),
}

impl State {
    #[must_use]
    pub fn new() -> Self {
        Self {
            filter: String::new(),
            context_target: None,
            context_pos: (0.0, 0.0),
        }
    }

    #[must_use]
    pub fn snapshot(&self) -> PanelState {
        PanelState::from_fragments(
            Some(serde_json::json!({ "filter": self.filter })),
            None,
            None,
        )
    }

    pub fn restore(&mut self, state: &PanelState) {
        if state.is_null() {
            self.filter.clear();
            self.context_target = None;
            self.context_pos = (0.0, 0.0);
            return;
        }
        if let Some(workspace) = state
            .fragment(PANEL_STATE_WORKSPACE)
            .and_then(Value::as_object)
        {
            self.filter = workspace
                .get("filter")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            self.context_target = None;
            self.context_pos = (0.0, 0.0);
        }
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

/// Standalone Session panel component. Owned by the application as a GPUI entity.
pub struct Panel {
    pub(crate) state: State,
    pub(crate) host: Rc<dyn Host>,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) scroll_handle: ScrollHandle,
    pub(crate) filter_focused: bool,
    pub(crate) edit_anchor: usize,
    pub(crate) edit_cursor: usize,
    pub(crate) ime_marked: Option<Range<usize>>,
    /// Shared caret blink phase, advanced by the single global 530ms tick.
    pub(crate) caret_blink: term_ui::CaretBlink,
    pub(crate) edit_dragging: bool,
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
            filter_focused: false,
            edit_anchor: 0,
            edit_cursor: 0,
            ime_marked: None,
            caret_blink: term_ui::CaretBlink::new(),
            edit_dragging: false,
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
    pub fn snapshot(&self) -> PanelState {
        self.state.snapshot()
    }

    #[must_use]
    pub fn context_target(&self) -> Option<&str> {
        self.state.context_target.as_deref()
    }

    #[must_use]
    pub fn context_pos(&self) -> (f32, f32) {
        self.state.context_pos
    }

    pub fn restore(&mut self, state: &PanelState) {
        self.state.restore(state);
        self.filter_focused = false;
        self.edit_anchor = 0;
        self.edit_cursor = 0;
        self.ime_marked = None;
        self.caret_blink.reset();
    }

    #[must_use]
    pub fn filter_focused(&self) -> bool {
        self.filter_focused
    }

    /// An activity event (focus, click, typing, IME, programmatic rewrite):
    /// show the caret and restart the blink phase.
    pub(crate) fn reset_caret(&mut self) {
        self.caret_blink.reset();
    }

    /// One global-tick step; flips the blink phase only while the filter input
    /// is active, so an idle panel never toggles. Called from the single
    /// 530ms tick in the application shell, never from a private timer.
    pub fn tick_caret(&mut self, cx: &mut Context<Self>) {
        if self.filter_focused {
            self.caret_blink.tick();
            cx.notify();
        }
    }

    /// Whether the filter caret should be painted: active filter, panel
    /// holding window focus, active window, collapsed selection and a visible
    /// blink phase. Render-time focus facts are the source of truth, so a
    /// stale filter-focus flag can never keep a caret on screen.
    #[must_use]
    pub fn caret_paintable(
        &self,
        focused: bool,
        window_active: bool,
        selection: Option<(usize, usize)>,
    ) -> bool {
        term_ui::caret_visible(
            self.filter_focused && focused,
            window_active,
            selection,
            self.caret_blink.visible(),
        )
    }

    /// Selection highlight shows only while the filter is focused in an active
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

    /// Drop stale filter focus after the panel loses focus. Text and selection
    /// data stay intact so refocusing restores them.
    pub fn clear_stale_field(&mut self) -> bool {
        if !self.filter_focused {
            return false;
        }
        self.filter_focused = false;
        true
    }

    pub fn activate_filter(&mut self, cx: &mut Context<Self>) {
        self.filter_focused = true;
        self.edit_cursor = self.state.filter.len();
        self.edit_anchor = self.edit_cursor;
        self.ime_marked = None;
        self.reset_caret();
        cx.notify();
    }

    pub(crate) fn open_context(
        &mut self,
        target: String,
        ev: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.host.close_popovers(&mut *cx);
        self.state.context_target = Some(target);
        self.state.context_pos = (ev.position.x / gpui::px(1.0), ev.position.y / gpui::px(1.0));
        self.host.open_context_popup(window, &mut *cx);
        cx.stop_propagation();
        cx.notify();
    }

    pub fn handle_menu_action(
        &mut self,
        id: &str,
        action: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.host.close_popovers(&mut *cx);
        self.host.handle_tab_action(id, action, window, &mut *cx);
        cx.notify();
    }
}

impl Focusable for Panel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::IntoElement as _;

    struct FakeHost;

    impl Host for FakeHost {
        fn theme(&self, _cx: &App) -> MetroTheme {
            MetroTheme::for_mode(term_theme::MetroThemeMode::Dark)
        }
        fn active_tab_id(&self, _cx: &App) -> Option<String> {
            None
        }
        fn tabs(&self, _cx: &App) -> Vec<SessionTabView> {
            Vec::new()
        }
        fn activate_tab(&self, _id: &str, _cx: &mut App) {}
        fn reorder_tab(&self, _dragged: &str, _before: &str, _cx: &mut App) {}
        fn open_context_popup(&self, _window: &mut Window, _cx: &mut App) {}
        fn close_popovers(&self, _cx: &mut App) {}
        fn handle_tab_action(
            &self,
            _id: &str,
            _action: usize,
            _window: &mut Window,
            _cx: &mut App,
        ) {
        }
        fn focus_active_terminal(&self, _window: &mut Window, _cx: &mut App) {}
        fn render_agent_indicator(
            &self,
            _idx: usize,
            _state: &str,
            _ui: &UiTokens,
            _cx: &mut App,
        ) -> AnyElement {
            gpui::div().into_any_element()
        }
    }

    #[test]
    fn fake_host_satisfies_contract() {
        let host: Rc<dyn Host> = Rc::new(FakeHost);
        let _ = host;
    }

    #[test]
    fn workspace_snapshot_keeps_only_filter() {
        let mut state = State::new();
        state.filter = "ssh".into();
        state.context_target = Some("tab-1".into());
        let value = serde_json::to_value(state.snapshot()).unwrap();
        assert_eq!(value["workspace"]["filter"], serde_json::json!("ssh"));
        assert!(value.get("settings").is_none());
    }

    #[test]
    fn restore_sets_filter_and_clears_transient_anchor() {
        let mut state = State::new();
        state.context_target = Some("tab-1".into());
        state.restore(&PanelState::from_fragments(
            Some(serde_json::json!({ "filter": "gateway" })),
            None,
            None,
        ));
        assert_eq!(state.filter, "gateway");
        assert!(state.context_target.is_none());
        state.restore(&PanelState::default());
        assert!(state.filter.is_empty());
    }

    #[test]
    fn context_rows_match_session_actions() {
        let rows = context_menu_rows();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].0, 0);
        assert_eq!(rows[3].0, 7);
        assert!(rows[3].4);
    }
}
