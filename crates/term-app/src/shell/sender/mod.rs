//! Application adapter for the Sender panel crate: host services.
use super::*;
use term_sender::{Host as SenderHost, SendTarget, TabSummary};

struct SenderLeaseTarget {
    lease: term_core::SessionInputLease,
}

impl SendTarget for SenderLeaseTarget {
    fn is_current(&self) -> bool {
        self.lease.is_current()
    }

    fn try_send_raw(&self, bytes: Vec<u8>) -> bool {
        self.lease.try_send_raw(bytes)
    }
}

pub(in crate::shell) struct SenderHostAdapter {
    workbench: WeakEntity<Workbench>,
}

impl SenderHostAdapter {
    pub(in crate::shell) fn new(workbench: WeakEntity<Workbench>) -> Self {
        Self { workbench }
    }
}

impl SenderHost for SenderHostAdapter {
    fn theme(&self, cx: &App) -> MetroTheme {
        panel_host::theme(&self.workbench, cx)
    }

    fn mono_font_family(&self, cx: &App) -> SharedString {
        self.workbench
            .upgrade()
            .map(|wb| wb.read(cx).mono_font_family.clone())
            .unwrap_or_else(|| SharedString::from(BUNDLED_TERMINAL_FONT_FAMILY))
    }

    fn is_locked(&self, cx: &App) -> bool {
        panel_host::is_locked(&self.workbench, cx)
    }

    fn tabs(&self, cx: &App) -> Vec<TabSummary> {
        self.workbench
            .upgrade()
            .map(|wb| {
                wb.read(cx)
                    .tabs
                    .iter()
                    .map(|tab| TabSummary {
                        id: tab.id.clone(),
                        title: tab.title.clone(),
                        local: tab.profile.transport == TransportKind::Local,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn active_tab_id(&self, cx: &App) -> Option<String> {
        self.workbench.upgrade().and_then(|wb| {
            let wb = wb.read(cx);
            wb.tabs.get(wb.active_tab_idx).map(|tab| tab.id.clone())
        })
    }

    fn active_tab_is_local(&self, cx: &App) -> bool {
        self.workbench.upgrade().is_some_and(|wb| {
            let wb = wb.read(cx);
            wb.tabs
                .get(wb.active_tab_idx)
                .is_some_and(|tab| tab.profile.transport == TransportKind::Local)
        })
    }

    fn resolve_targets(&self, tab_ids: &[String], cx: &App) -> Option<Vec<Rc<dyn SendTarget>>> {
        let wb = self.workbench.upgrade()?;
        let wb = wb.read(cx);
        let mut targets: Vec<Rc<dyn SendTarget>> = Vec::with_capacity(tab_ids.len());
        for id in tab_ids {
            let tab = wb.tabs.iter().find(|tab| &tab.id == id)?;
            let lease = tab.primary_view.read(cx).session.input_lease()?;
            targets.push(Rc::new(SenderLeaseTarget { lease }));
        }
        Some(targets)
    }

    fn set_status(&self, cx: &mut App, message: String) {
        panel_host::set_status(&self.workbench, cx, message);
    }

    fn toggle_target_popover(&self, window: &mut Window, cx: &mut App) {
        let Some(wb) = self.workbench.upgrade() else {
            return;
        };
        window.defer(cx, move |window, cx| {
            wb.update(cx, |wb, cx| {
                wb.toggle_popover(FloatingPopover::SenderTarget);
                wb.show_workbench_popup(FloatingPopover::SenderTarget, window, cx);
                cx.notify();
            });
        });
    }

    fn target_popover_open(&self, cx: &App) -> bool {
        self.workbench
            .upgrade()
            .is_some_and(|wb| wb.read(cx).active_popover == Some(FloatingPopover::SenderTarget))
    }

    fn close_popovers(&self, cx: &mut App) {
        panel_host::close_popovers(&self.workbench, cx);
    }

    fn focus_terminal(&self, window: &mut Window, cx: &mut App) {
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

    fn finish_background_run(&self, run_id: u64, cx: &mut App) -> bool {
        self.workbench.upgrade().is_some_and(|wb| {
            wb.update(cx, |wb, _| {
                let mut finished = false;
                for window in &mut wb.windows {
                    if let Some(state) = window.state.as_mut() {
                        if term_sender::finish_run_in_state(&mut state.sender_state, run_id) {
                            finished = true;
                        }
                    }
                }
                finished
            })
        })
    }
}

impl Workbench {
    /// Watch the Sender panel's focus so its stale active-field flag is cleared
    /// when the panel loses window focus or the window loses OS focus. Text and
    /// selection data survive the blur.
    pub(in crate::shell) fn observe_sender_focus(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus_handle = self.sender_panel.read(cx).focus_handle();
        cx.on_blur(&focus_handle, window, |this, _window, cx| {
            this.clear_sender_field(cx);
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.clear_sender_field(cx);
            }
        })
        .detach();
    }

    /// Clear a stale Sender input field after the panel or window loses focus.
    /// Text and selection data stay intact so refocusing restores them.
    fn clear_sender_field(&mut self, cx: &mut Context<Self>) {
        let cleared = self.sender_panel.update(cx, |panel, pcx| {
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

    pub fn dispatch_sender(&mut self, cx: &mut Context<Self>) {
        let panel = self.sender_panel.clone();
        cx.defer(move |cx| {
            panel.update(cx, |panel, pcx| panel.dispatch(pcx));
        });
    }

    pub(in crate::shell) fn sender_is_running(&self, cx: &App) -> bool {
        self.sender_panel.read(cx).is_running()
    }

    #[cfg(test)]
    pub(in crate::shell) fn sender_state<'a>(&self, cx: &'a App) -> &'a term_sender::State {
        self.sender_panel.read(cx).state()
    }

    #[cfg(test)]
    pub(in crate::shell) fn sender_update<R>(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut term_sender::Panel) -> R,
    ) -> R {
        self.sender_panel.update(cx, |panel, _| f(panel))
    }

    pub(in crate::shell) fn sender_append_selection(
        &mut self,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sender_panel
            .update(cx, |panel, cx| panel.append_selection(text, cx))
    }
}
