//! Application adapter for the Sender panel crate: host services and the
//! thin [`PanelPlugin`] wrapper holding the panel entity.
use super::*;
use term_sender::{Host as SenderHost, Panel as SenderPanel, SendTarget, TabSummary};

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
        self.workbench
            .upgrade()
            .map(|wb| wb.read(cx).theme.clone())
            .unwrap_or_else(|| MetroTheme::for_mode(MetroThemeMode::Dark))
    }

    fn mono_font_family(&self, cx: &App) -> SharedString {
        self.workbench
            .upgrade()
            .map(|wb| wb.read(cx).mono_font_family.clone())
            .unwrap_or_else(|| SharedString::from(BUNDLED_TERMINAL_FONT_FAMILY))
    }

    fn is_locked(&self, cx: &App) -> bool {
        self.workbench
            .upgrade()
            .is_some_and(|wb| wb.read(cx).lock_state.lock_view.is_some())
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
        if let Some(wb) = self.workbench.upgrade() {
            wb.update(cx, |wb, cx| {
                wb.status_message = message;
                cx.notify();
            });
        }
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
        if let Some(wb) = self.workbench.upgrade() {
            wb.update(cx, |wb, cx| {
                wb.close_popovers();
                cx.notify();
            });
        }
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

pub(in crate::shell) struct SenderPanelAdapter {
    entity: Entity<SenderPanel>,
}

impl SenderPanelAdapter {
    pub(in crate::shell) fn new(entity: Entity<SenderPanel>) -> Self {
        Self { entity }
    }
}

impl PanelPlugin for SenderPanelAdapter {
    fn view(&self) -> DockPanelView {
        DockPanelView::Sender
    }

    fn label_key(&self) -> &'static str {
        "Sender"
    }

    fn swatch(&self) -> ColorRgba {
        DockPanelView::Sender.swatch_color()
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

impl Workbench {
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
