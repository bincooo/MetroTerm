//! Remote samples are bound to the active tab, workspace and SSH lease.
use super::*;
use metroterm_monitor::remote::RemoteMonitorSampler;
use metroterm_session::{SharedSshLease, monitor::MonitorRequest};

#[derive(Default)]
pub(in crate::shell) struct RemoteMonitorState {
    pub(in crate::shell) tab_id: Option<String>,
    pub(in crate::shell) workspace: usize,
    pub(in crate::shell) lease: Option<SharedSshLease>,
    pub(in crate::shell) sampler: RemoteMonitorSampler,
    pub(in crate::shell) error: Option<String>,
    request: Option<MonitorRequest>,
    pub(in crate::shell) action: Option<MonitorRequest>,
    action_generation: u64,
    generation: u64,
    pub(in crate::shell) next_at: Option<Instant>,
}
impl RemoteMonitorState {
    fn cancel_request(&mut self) {
        if self.request.take().is_some() {
            self.generation = self.generation.wrapping_add(1);
        }
    }
    pub(in crate::shell) fn reset(&mut self) {
        self.cancel_request();
        self.action.take();
        self.action_generation = self.action_generation.wrapping_add(1);
        self.tab_id = None;
        self.lease = None;
        self.sampler = RemoteMonitorSampler::default();
        self.error = None;
        self.next_at = None;
    }
}
impl Workbench {
    pub(in crate::shell) fn set_monitor_interval(&mut self, seconds: u64) {
        self.monitor_interval_secs = seconds.clamp(1, 5);
        self.monitor_next_at =
            Some(Instant::now() + Duration::from_secs(self.monitor_interval_secs));
        self.remote_monitor.next_at =
            Some(Instant::now() + Duration::from_secs(self.monitor_interval_secs));
    }
    pub(in crate::shell) fn invalidate_remote_monitor(&mut self) {
        if self.remote_monitor.action.is_some() {
            self.status_message =
                tr("Remote process action interrupted; its outcome may be unknown.").to_owned();
        }
        self.remote_monitor.reset();
    }
    pub(in crate::shell) fn remote_monitor_matches_active(&self) -> bool {
        self.tabs.get(self.active_tab_idx).is_some_and(|tab| {
            tab.profile.transport == TransportKind::Ssh
                && self.remote_monitor.tab_id.as_deref() == Some(tab.id.as_str())
        }) && self.remote_monitor.workspace == self.current_window
    }
    pub(in crate::shell) fn current_remote_monitor(&self) -> bool {
        self.remote_monitor_matches_active()
            && self
                .remote_monitor
                .lease
                .as_ref()
                .is_some_and(SharedSshLease::is_current)
    }
    pub(in crate::shell) fn poll_remote_monitor(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            self.invalidate_remote_monitor();
            return;
        };
        if tab.profile.transport != TransportKind::Ssh {
            self.invalidate_remote_monitor();
            return;
        }
        let tab_id = tab.id.clone();
        let view = tab.primary_view.clone();
        if self.remote_monitor.tab_id.as_deref() != Some(tab_id.as_str())
            || self.remote_monitor.workspace != self.current_window
            || self
                .remote_monitor
                .lease
                .as_ref()
                .is_some_and(|lease| !lease.is_current())
        {
            self.invalidate_remote_monitor();
            self.remote_monitor.tab_id = Some(tab_id.clone());
            self.remote_monitor.workspace = self.current_window;
            cx.notify();
        }
        if self.monitor.paused || !self.is_dock_view_visible(DockPanelView::Monitor) {
            self.remote_monitor.cancel_request();
            return;
        }
        if self.remote_monitor.request.is_some()
            || self
                .remote_monitor
                .next_at
                .is_some_and(|t| Instant::now() < t)
        {
            return;
        }
        let Some(lease) = view.read(cx).session.shared_ssh() else {
            self.remote_monitor.error = Some(tr("SSH session is disconnected.").to_owned());
            self.remote_monitor.next_at =
                Some(Instant::now() + Duration::from_secs(self.monitor_interval_secs));
            cx.notify();
            return;
        };
        let guard = lease.clone();
        let workspace = self.current_window;
        self.remote_monitor.lease = Some(lease.clone());
        self.remote_monitor.generation = self.remote_monitor.generation.wrapping_add(1);
        let generation = self.remote_monitor.generation;
        let request = metroterm_session::monitor::sample(lease);
        let result = request.result.clone();
        self.remote_monitor.request = Some(request);
        cx.spawn(async move |weak, cx| {
            let result = result
                .recv()
                .await
                .unwrap_or_else(|_| Err("Remote monitor worker stopped".into()));
            let _ = weak.update(cx, |this, cx| {
                if this.remote_monitor.generation != generation
                    || this.current_window != workspace
                    || !this.current_remote_monitor()
                    || !guard.is_current()
                {
                    return;
                }
                this.remote_monitor.request.take();
                this.remote_monitor.next_at =
                    Some(Instant::now() + Duration::from_secs(this.monitor_interval_secs));
                if this.monitor.paused || !this.is_dock_view_visible(DockPanelView::Monitor) {
                    return;
                }
                this.remote_monitor.error = match result {
                    Ok(text) => this.remote_monitor.sampler.ingest(&text).err(),
                    Err(error) => Some(error),
                };
                if this.remote_monitor.error.is_some() {
                    this.remote_monitor.sampler = RemoteMonitorSampler::default();
                    this.monitor_selected_process = None;
                } else if this.monitor_selected_process.is_some_and(|(pid, start)| {
                    !this
                        .remote_monitor
                        .sampler
                        .latest
                        .top_processes
                        .iter()
                        .any(|p| p.pid == pid && p.start_ticks == start)
                }) {
                    this.monitor_selected_process = None;
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(in crate::shell) fn request_remote_process_action(
        &mut self,
        target: MonitorProcessTarget,
        action: metroterm_session::monitor::RemoteProcessAction,
        cx: &mut Context<Self>,
    ) {
        if !self.monitor_target_is_current(&target) {
            return;
        }
        if self.remote_monitor.action.is_some() {
            self.status_message = tr("Remote process action is already running.").to_owned();
            return;
        }
        let Some(lease) = target.remote_lease.clone() else {
            return;
        };
        let guard = lease.clone();
        self.remote_monitor.action_generation =
            self.remote_monitor.action_generation.wrapping_add(1);
        let generation = self.remote_monitor.action_generation;
        let request = metroterm_session::monitor::process_action(
            lease,
            target.pid,
            target.start_ticks,
            action,
        );
        let result = request.result.clone();
        self.remote_monitor.action = Some(request);
        self.status_message = tr("Remote process action requested.").to_owned();
        cx.spawn(async move |weak, cx| {
            let result = result
                .recv()
                .await
                .unwrap_or_else(|_| Err("Remote process worker stopped".into()));
            let _ = weak.update(cx, |this, cx| {
                if this.remote_monitor.action_generation != generation
                    || !guard.is_current()
                    || !this.monitor_target_is_current(&target)
                {
                    return;
                }
                this.remote_monitor.action.take();
                match result {
                    Ok(text)
                        if matches!(
                            action,
                            metroterm_session::monitor::RemoteProcessAction::CopyCommand
                        ) =>
                    {
                        let command = text.strip_suffix('\n').unwrap_or(&text).to_owned();
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(command));
                        this.status_message = tr("Remote command copied.").to_owned();
                    }
                    Ok(_) => {
                        this.status_message = tr("Remote process action completed.").to_owned()
                    }
                    Err(error) => {
                        this.status_message =
                            tr("Remote process action failed: {error}").replace("{error}", &error)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
