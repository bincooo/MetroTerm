//! Application adapter for the Monitor panel crate: host services and panel
//! plugin adapter.
use super::*;
use term_core::SharedSshLease;
use term_monitor::{
    Host as MonitorHost, MonitorProcessAction, MonitorProcessTarget, MonitorSource,
    Panel as MonitorPanel,
};

pub(in crate::shell) struct MonitorHostAdapter {
    workbench: WeakEntity<Workbench>,
}

impl MonitorHostAdapter {
    pub(in crate::shell) fn new(workbench: WeakEntity<Workbench>) -> Self {
        Self { workbench }
    }
}

impl MonitorHost for MonitorHostAdapter {
    fn theme(&self, cx: &App) -> MetroTheme {
        self.workbench
            .upgrade()
            .map(|wb| wb.read(cx).theme.clone())
            .unwrap_or_else(|| MetroTheme::for_mode(MetroThemeMode::Dark))
    }

    fn is_locked(&self, cx: &App) -> bool {
        self.workbench
            .upgrade()
            .is_some_and(|wb| wb.read(cx).lock_state.lock_view.is_some())
    }

    fn source(&self, cx: &App) -> MonitorSource {
        let Some(wb) = self.workbench.upgrade() else {
            return MonitorSource::default();
        };
        let wb = wb.read(cx);
        let tab = wb.tabs.get(wb.active_tab_idx);
        let remote = tab.is_some_and(|tab| tab.profile.transport == TransportKind::Ssh);
        let local_allowed = cfg!(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "windows"
        )) && tab
            .is_some_and(|tab| tab.profile.transport.permits_local_filer());
        let lease: Option<SharedSshLease> = if remote {
            tab.and_then(|tab| tab.primary_view.read(cx).session.shared_ssh())
                .filter(SharedSshLease::is_current)
        } else {
            None
        };
        MonitorSource {
            workspace: wb.current_window,
            tab_id: tab.map(|tab| tab.id.clone()),
            remote,
            local_allowed,
            lease,
        }
    }

    fn is_panel_visible(&self, cx: &App) -> bool {
        self.workbench
            .upgrade()
            .is_some_and(|wb| wb.read(cx).is_dock_view_visible(DockPanelView::Monitor))
    }

    fn interval_popover_open(&self, cx: &App) -> bool {
        self.workbench
            .upgrade()
            .is_some_and(|wb| wb.read(cx).active_popover == Some(FloatingPopover::MonitorInterval))
    }

    fn toggle_interval_popup(&self, window: &mut Window, cx: &mut App) {
        let Some(wb) = self.workbench.upgrade() else {
            return;
        };
        window.defer(cx, move |window, cx| {
            wb.update(cx, |wb, cx| {
                wb.toggle_popover(FloatingPopover::MonitorInterval);
                wb.show_workbench_popup(FloatingPopover::MonitorInterval, window, cx);
                cx.notify();
            });
        });
    }

    fn process_popover_open(&self, cx: &App) -> bool {
        self.workbench.upgrade().is_some_and(|wb| {
            wb.read(cx).active_popover == Some(FloatingPopover::MonitorProcessContext)
        })
    }

    fn open_process_popup(&self, window: &mut Window, cx: &mut App) {
        let Some(wb) = self.workbench.upgrade() else {
            return;
        };
        window.defer(cx, move |window, cx| {
            wb.update(cx, |wb, cx| {
                term_ui::dismiss_metro_tooltips(cx);
                wb.close_popovers();
                wb.active_popover = Some(FloatingPopover::MonitorProcessContext);
                wb.bump_menu_anim();
                wb.show_workbench_popup(FloatingPopover::MonitorProcessContext, window, cx);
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

    fn set_status(&self, cx: &mut App, message: String) {
        if let Some(wb) = self.workbench.upgrade() {
            wb.update(cx, |wb, cx| {
                wb.status_message = message;
                cx.notify();
            });
        }
    }

    fn ask_process_signal(
        &self,
        _target: MonitorProcessTarget,
        _signal: term_monitor::ProcessSignal,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(wb) = self.workbench.upgrade() {
            wb.update(cx, |wb, cx| {
                wb.ask_window_dialog(WindowDialog::SignalProcess, window, cx);
            });
        }
    }
}

pub(in crate::shell) struct MonitorPanelAdapter {
    entity: Entity<MonitorPanel>,
}

impl MonitorPanelAdapter {
    pub(in crate::shell) fn new(entity: Entity<MonitorPanel>) -> Self {
        Self { entity }
    }
}

impl PanelPlugin for MonitorPanelAdapter {
    fn view(&self) -> DockPanelView {
        DockPanelView::Monitor
    }

    fn label_key(&self) -> &'static str {
        "Monitor"
    }

    fn swatch(&self) -> ColorRgba {
        DockPanelView::Monitor.swatch_color()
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
    pub(in crate::shell) fn monitor_activated(&mut self, cx: &mut Context<Self>) {
        let panel = self.monitor_panel.clone();
        cx.defer(move |cx| {
            panel.update(cx, |panel, pcx| panel.on_activated(pcx));
        });
    }

    #[cfg(test)]
    pub(in crate::shell) fn poll_monitor(&mut self, cx: &mut Context<Self>) {
        self.monitor_panel.update(cx, |panel, pcx| panel.poll(pcx));
    }

    pub(in crate::shell) fn set_monitor_interval(&mut self, seconds: u64, cx: &mut Context<Self>) {
        self.monitor_panel
            .update(cx, |panel, pcx| panel.set_interval(seconds, pcx));
    }

    pub(in crate::shell) fn monitor_interval(&self, cx: &App) -> u64 {
        self.monitor_panel.read(cx).interval_secs()
    }

    pub(in crate::shell) fn confirm_monitor_signal(&mut self, cx: &mut Context<Self>) {
        let panel = self.monitor_panel.clone();
        cx.defer(move |cx| {
            panel.update(cx, |panel, pcx| panel.confirm_signal(pcx));
        });
    }

    pub(in crate::shell) fn monitor_process_action(
        &mut self,
        action: MonitorProcessAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = self.monitor_panel.clone();
        window.defer(cx, move |window, cx| {
            panel.update(cx, |panel, pcx| {
                panel.monitor_process_action(action, window, pcx)
            });
        });
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_read<R>(
        &self,
        cx: &App,
        f: impl FnOnce(&MonitorPanel) -> R,
    ) -> R {
        f(self.monitor_panel.read(cx))
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_is_current_remote(&self, cx: &App) -> bool {
        let panel = self.monitor_panel.read(cx);
        let source = panel.source(cx);
        panel.current_remote_monitor(&source)
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_window_visible(&self, cx: &App) -> bool {
        self.monitor_panel.read(cx).state().window_visible
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_set_paused(&mut self, cx: &mut Context<Self>, paused: bool) {
        self.monitor_panel
            .update(cx, |panel, _| panel.state_mut().sampler.paused = paused);
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_local_history_len(&self, cx: &App) -> usize {
        self.monitor_panel
            .read(cx)
            .state()
            .sampler
            .history
            .cpu
            .len()
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_remote_history_len(&self, cx: &App) -> usize {
        self.monitor_panel
            .read(cx)
            .state()
            .remote
            .sampler
            .history
            .cpu
            .len()
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_local_history_empty(&self, cx: &App) -> bool {
        self.monitor_panel
            .read(cx)
            .state()
            .sampler
            .history
            .cpu
            .is_empty()
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_remote_ready(&self, cx: &App) -> bool {
        let panel = self.monitor_panel.read(cx);
        let source = panel.source(cx);
        panel.current_remote_monitor(&source)
            && !panel.state().remote.sampler.latest.hostname.is_empty()
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_remote_latest(
        &self,
        cx: &App,
    ) -> term_monitor::MonitorSnapshot {
        self.monitor_panel
            .read(cx)
            .state()
            .remote
            .sampler
            .latest
            .clone()
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_remote_processes(
        &self,
        cx: &App,
    ) -> Vec<term_monitor::ProcessEntry> {
        self.monitor_panel
            .read(cx)
            .state()
            .remote
            .sampler
            .latest
            .top_processes
            .clone()
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_local_processes(
        &self,
        cx: &App,
    ) -> Vec<term_monitor::ProcessEntry> {
        self.monitor_panel
            .read(cx)
            .state()
            .sampler
            .latest
            .top_processes
            .clone()
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_remote_tab_active(&self, cx: &App) -> bool {
        self.monitor_panel.read(cx).state().remote.tab_id.is_some()
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_remote_lease(&self, cx: &App) -> Option<SharedSshLease> {
        self.monitor_panel.read(cx).state().remote.lease.clone()
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_remote_action_running(&self, cx: &App) -> bool {
        self.monitor_panel.read(cx).state().remote.action.is_some()
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_set_remote_next_now(&mut self, cx: &mut Context<Self>) {
        self.monitor_panel
            .update(cx, |panel, _| panel.state_mut().remote.next_at = None);
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_set_process_target(
        &mut self,
        cx: &mut Context<Self>,
        target: Option<MonitorProcessTarget>,
    ) {
        self.monitor_panel
            .update(cx, |panel, _| panel.state_mut().process_target = target);
    }

    #[cfg(test)]
    pub(in crate::shell) fn monitor_sample(&mut self, cx: &mut Context<Self>) {
        self.monitor_panel
            .update(cx, |panel, pcx| panel.sample(pcx));
    }
}
