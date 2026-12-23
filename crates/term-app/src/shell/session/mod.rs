//! Application adapter for the Session panel crate: host services over the
//! shared terminal tabs.
use super::*;
use term_session::{Host as SessionHost, SessionAgentView, SessionTabKind, SessionTabView};
use term_theme::UiTokens;

mod auth;
mod key;
mod tab;
mod window;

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
        panel_host::theme(&self.workbench, cx)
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
        panel_host::close_popovers(&self.workbench, cx);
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

// These labels are application-owned; user-provided names are interpolated only
// after translating the surrounding template and are never passed to the catalog.
impl Workbench {
    /// Watch the Session panel's focus so its stale filter-focus flag is
    /// cleared when the panel loses window focus or the window loses OS
    /// focus. Text and selection data survive the blur.
    pub(in crate::shell) fn observe_session_focus(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus_handle = self.session_panel.read(cx).focus_handle();
        cx.on_blur(&focus_handle, window, |this, _window, cx| {
            this.clear_session_field(cx);
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.clear_session_field(cx);
            }
        })
        .detach();
    }

    /// Clear a stale Session filter focus, notifying the panel and shell.
    fn clear_session_field(&mut self, cx: &mut Context<Self>) {
        let cleared = self.session_panel.update(cx, |panel, pcx| {
            let cleared = panel.clear_stale_field();
            if cleared {
                pcx.notify();
            }
            cleared
        });
        if cleared {
            cx.notify();
        }
    }

    pub(in crate::shell) fn panel_label(&self, view: DockPanelView) -> &'static str {
        self.panel_registry.label(view)
    }
}

#[cfg(test)]
pub(in crate::shell) fn workspace_tooltip(name: &str, count: usize) -> String {
    i18n(if count == 1 {
        "{name} · {count} tab; right-click to manage"
    } else {
        "{name} · {count} tabs; right-click to manage"
    })
    .replace("{count}", &count.to_string())
    .replace("{name}", name)
}

pub(in crate::shell) fn is_tmux_command(key: &str, modifiers: &gpui::Modifiers) -> bool {
    if modifiers.platform || (modifiers.control && modifiers.alt) {
        return false;
    }
    if modifiers.shift && key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() {
        return false;
    }
    if modifiers.control || modifiers.alt {
        return !modifiers.shift
            && ((modifiers.control && key == "b") || SplitDirection::from_key(key).is_some());
    }
    matches!(
        key,
        "%" | "percent"
            | "\""
            | "quotedbl"
            | "!"
            | "exclam"
            | "z"
            | "x"
            | "n"
            | "p"
            | "o"
            | ";"
            | "semicolon"
            | "{"
            | "braceleft"
            | "}"
            | "braceright"
            | "&"
            | "ampersand"
            | ","
            | "comma"
            | "c"
            | "0"
            | "1"
            | "2"
            | "3"
            | "4"
            | "5"
            | "6"
            | "7"
            | "8"
            | "9"
    ) || SplitDirection::from_key(key).is_some()
}
