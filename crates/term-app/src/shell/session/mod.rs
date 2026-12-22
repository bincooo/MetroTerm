//! Application adapter for the Session panel crate: host services and panel
//! plugin adapter over shared terminal tabs.
use super::*;
use term_session::{
    Host as SessionHost, Panel as SessionPanel, SessionAgentView, SessionTabKind, SessionTabView,
};
use term_theme::UiTokens;

pub(in crate::shell) struct SessionHostAdapter {
    workbench: WeakEntity<Workbench>,
}

impl SessionHostAdapter {
    pub(in crate::shell) fn new(workbench: WeakEntity<Workbench>) -> Self {
        Self { workbench }
    }
}

impl SessionHost for SessionHostAdapter {
    fn theme(&self, cx: &App) -> MetroTheme {
        self.workbench
            .upgrade()
            .map(|wb| wb.read(cx).theme.clone())
            .unwrap_or_else(|| MetroTheme::for_mode(MetroThemeMode::Dark))
    }

    fn active_tab_id(&self, cx: &App) -> Option<String> {
        self.workbench.upgrade().and_then(|wb| {
            let wb = wb.read(cx);
            wb.tabs.get(wb.active_tab_idx).map(|tab| tab.id.clone())
        })
    }

    fn tabs(&self, cx: &App) -> Vec<SessionTabView> {
        let Some(wb) = self.workbench.upgrade() else {
            return Vec::new();
        };
        let wb = wb.read(cx);
        wb.tabs
            .iter()
            .map(|tab| {
                let session = &tab.primary_view.read(cx).session;
                let endpoint = tab.profile.endpoint_summary();
                let summary = if tab.profile.transport == TransportKind::Local {
                    format!("{} · {endpoint}", i18n("Local"))
                } else {
                    endpoint
                };
                let transport = match tab.profile.transport {
                    TransportKind::Local => SessionTabKind::Local,
                    TransportKind::Ssh => SessionTabKind::Ssh,
                    TransportKind::Telnet => SessionTabKind::Telnet,
                    TransportKind::RawTcp => SessionTabKind::RawTcp,
                    TransportKind::Serial => SessionTabKind::Serial,
                };
                let agent = session.agent_status().map(|agent| SessionAgentView {
                    name: agent.name.to_string(),
                    state: agent.state.to_string(),
                    label: crate::shell::agent::session_agent_state_label(agent.state),
                });
                SessionTabView {
                    id: tab.id.clone(),
                    title: tab.title.clone(),
                    summary,
                    folder_chain: wb.explorer_folder_chain(cx, tab.profile.folder_id.as_deref()),
                    transport,
                    alive: session.is_alive(),
                    status_label: i18n(session_status_label(
                        session.runtime_state(),
                        tab.profile.transport == TransportKind::Local,
                        wb.spawn_real_pty,
                    ))
                    .to_string(),
                    agent,
                }
            })
            .collect()
    }

    fn activate_tab(&self, id: &str, cx: &mut App) {
        if let Some(wb) = self.workbench.upgrade() {
            let id = id.to_string();
            wb.update(cx, |wb, cx| {
                if let Some(idx) = wb.tabs.iter().position(|tab| tab.id == id) {
                    wb.activate_terminal_tab(idx, cx);
                    cx.notify();
                }
            });
        }
    }

    fn reorder_tab(&self, dragged: &str, before: &str, cx: &mut App) {
        if let Some(wb) = self.workbench.upgrade() {
            let dragged = dragged.to_string();
            let before = before.to_string();
            wb.update(cx, |wb, cx| {
                let drag = TerminalTabDrag {
                    id: dragged,
                    workspace: wb.current_window,
                    label: String::new(),
                    icon: IconName::Terminal,
                    ui: wb.theme.ui,
                    cursor_offset: point(px(0.0), px(0.0)),
                };
                wb.reorder_session_list_tab(&drag, &before, cx);
            });
        }
    }

    fn open_context_popup(&self, window: &mut Window, cx: &mut App) {
        let Some(wb) = self.workbench.upgrade() else {
            return;
        };
        window.defer(cx, move |window, cx| {
            wb.update(cx, |wb, cx| {
                term_ui::dismiss_metro_tooltips(cx);
                wb.close_popovers();
                let target = wb
                    .session_panel
                    .read(&*cx)
                    .context_target()
                    .map(str::to_owned);
                wb.terminal_context_target = target;
                wb.active_popover = Some(FloatingPopover::SessionListContext);
                wb.bump_menu_anim();
                wb.show_workbench_popup(FloatingPopover::SessionListContext, window, cx);
                wb.active_input = ActiveTextInput::None;
                cx.notify();
            });
        });
    }

    fn close_popovers(&self, cx: &mut App) {
        if let Some(wb) = self.workbench.upgrade() {
            wb.update(cx, |wb, cx| {
                wb.close_popovers();
                cx.notify();
            });
        }
    }

    fn handle_tab_action(&self, id: &str, action: usize, window: &mut Window, cx: &mut App) {
        if let Some(wb) = self.workbench.upgrade() {
            let id = id.to_string();
            wb.update(cx, |wb, cx| {
                wb.terminal_context_target = Some(id);
                wb.handle_terminal_tab_context_action(action, window, cx);
                cx.notify();
            });
        }
    }

    fn focus_active_terminal(&self, window: &mut Window, cx: &mut App) {
        if let Some(wb) = self.workbench.upgrade() {
            wb.update(cx, |wb, cx| {
                if let Some(tab) = wb.tabs.get(wb.active_tab_idx) {
                    let focus = tab.primary_view.read(cx).focus_handle.clone();
                    window.focus(&focus, cx);
                } else {
                    window.focus(&wb.focus_handle, cx);
                }
            });
        }
    }

    fn render_agent_indicator(
        &self,
        idx: usize,
        state: &str,
        ui: &UiTokens,
        _cx: &mut App,
    ) -> gpui::AnyElement {
        crate::shell::agent::agent_state_indicator(idx, state, ui)
    }
}

pub(in crate::shell) struct SessionPanelAdapter {
    entity: Entity<SessionPanel>,
}

impl SessionPanelAdapter {
    pub(in crate::shell) fn new(entity: Entity<SessionPanel>) -> Self {
        Self { entity }
    }
}

impl PanelPlugin for SessionPanelAdapter {
    fn view(&self) -> DockPanelView {
        DockPanelView::Sessions
    }

    fn label_key(&self) -> &'static str {
        "Session"
    }

    fn swatch(&self) -> ColorRgba {
        DockPanelView::Sessions.swatch_color()
    }

    fn show_in_switcher(&self) -> bool {
        true
    }

    fn focus_handle(&self, _wb: &Workbench, cx: &App) -> FocusHandle {
        self.entity.read(cx).focus_handle()
    }

    fn render_body(&self, _wb: &Workbench, _cx: &mut Context<Workbench>) -> gpui::AnyElement {
        self.entity.clone().into_any_element()
    }
}
