//! Sampling, remote polling and process actions for the Monitor panel.
use crate::domain::remote_domain::RemoteMonitorSampler;
use crate::{
    MonitorProcessAction, MonitorProcessTarget, MonitorSource, Panel, RemoteProcessAction,
};
use gpui::{Context, ParentElement, Styled};
use std::time::{Duration, Instant};
use term_i18n::{i18n, i18n_args};

impl Panel {
    pub fn sample(&mut self, cx: &mut Context<Self>) {
        let source = self.host.source(&*cx);
        if !self.state.should_sample(
            self.host.is_panel_visible(&*cx),
            self.state.window_visible,
            source.local_allowed,
        ) {
            return;
        }
        self.state.sampler.sample_now();
        self.state.next_at = Some(Instant::now() + Duration::from_secs(self.state.interval_secs));
        if self.state.selected_process.is_some_and(|(pid, start)| {
            !self
                .state
                .sampler
                .latest
                .top_processes
                .iter()
                .any(|p| p.pid == pid && p.start_ticks == start)
        }) {
            self.state.selected_process = None;
        }
    }

    /// Poll local sampling deadlines and remote monitor requests.
    pub fn poll(&mut self, cx: &mut Context<Self>) {
        self.sync_source(cx);
        if self.state.window_visible
            && self.host.is_panel_visible(&*cx)
            && !self.state.sampler.paused
            && self.state.next_at.is_none_or(|next| Instant::now() >= next)
        {
            self.sample(cx);
        }
        self.poll_remote_monitor(cx);
    }

    pub fn set_interval(&mut self, seconds: u64, cx: &mut Context<Self>) {
        self.state.interval_secs = seconds.clamp(1, 5);
        self.state.next_at = Some(Instant::now() + Duration::from_secs(self.state.interval_secs));
        self.state.remote.next_at =
            Some(Instant::now() + Duration::from_secs(self.state.interval_secs));
        cx.notify();
    }

    pub fn invalidate_remote_monitor(&mut self, cx: &mut Context<Self>) {
        if self.state.remote.action.is_some() {
            self.host.set_status(
                cx,
                i18n("Remote process action interrupted; its outcome may be unknown.").to_string(),
            );
        }
        self.state.remote.reset();
    }

    pub fn remote_monitor_matches_active(&self, source: &MonitorSource) -> bool {
        source.remote
            && source.tab_id.is_some()
            && self.state.remote.tab_id.as_deref() == source.tab_id.as_deref()
            && self.state.remote.workspace == source.workspace
    }

    pub fn current_remote_monitor(&self, source: &MonitorSource) -> bool {
        self.remote_monitor_matches_active(source)
            && self
                .state
                .remote
                .lease
                .as_ref()
                .is_some_and(|lease| lease.is_current())
    }

    pub fn poll_remote_monitor(&mut self, cx: &mut Context<Self>) {
        let source = self.host.source(&*cx);
        if !source.remote {
            self.invalidate_remote_monitor(cx);
            return;
        }
        let Some(tab_id) = source.tab_id.clone() else {
            self.invalidate_remote_monitor(cx);
            return;
        };
        if self.state.remote.tab_id.as_deref() != Some(tab_id.as_str())
            || self.state.remote.workspace != source.workspace
            || self
                .state
                .remote
                .lease
                .as_ref()
                .is_some_and(|lease| !lease.is_current())
        {
            self.invalidate_remote_monitor(cx);
            self.state.remote.tab_id = Some(tab_id);
            self.state.remote.workspace = source.workspace;
            cx.notify();
        }
        if self.state.sampler.paused
            || !self.host.is_panel_visible(&*cx)
            || !self.state.window_visible
        {
            self.state.remote.cancel_request();
            return;
        }
        if self.state.remote.request.is_some()
            || self
                .state
                .remote
                .next_at
                .is_some_and(|next| Instant::now() < next)
        {
            return;
        }
        let Some(lease) = source.lease else {
            self.state.remote.error = Some(i18n("SSH session is disconnected.").to_string());
            self.state.remote.next_at =
                Some(Instant::now() + Duration::from_secs(self.state.interval_secs));
            cx.notify();
            return;
        };
        let guard = lease.clone();
        let workspace = source.workspace;
        self.state.remote.lease = Some(lease.clone());
        self.state.remote.generation = self.state.remote.generation.wrapping_add(1);
        let generation = self.state.remote.generation;
        let request = term_core::monitor::sample(lease);
        let result = request.result.clone();
        self.state.remote.request = Some(request);
        let interval = self.state.interval_secs;
        cx.spawn(async move |weak, cx| {
            let result = result
                .recv()
                .await
                .unwrap_or_else(|_| Err("Remote monitor worker stopped".into()));
            let _ = weak.update(cx, |panel, cx| {
                let source = panel.host.source(&*cx);
                if panel.state.remote.generation != generation
                    || source.workspace != workspace
                    || !panel.current_remote_monitor(&source)
                    || !guard.is_current()
                {
                    return;
                }
                panel.state.remote.request.take();
                panel.state.remote.next_at = Some(Instant::now() + Duration::from_secs(interval));
                if panel.state.sampler.paused || !panel.host.is_panel_visible(&*cx) {
                    return;
                }
                panel.state.remote.error = match result {
                    Ok(text) => panel.state.remote.sampler.ingest(&text).err(),
                    Err(error) => Some(error),
                };
                if panel.state.remote.error.is_some() {
                    panel.state.remote.sampler = RemoteMonitorSampler::default();
                    panel.state.selected_process = None;
                } else if panel.state.selected_process.is_some_and(|(pid, start)| {
                    !panel
                        .state
                        .remote
                        .sampler
                        .latest
                        .top_processes
                        .iter()
                        .any(|p| p.pid == pid && p.start_ticks == start)
                }) {
                    panel.state.selected_process = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn monitor_target_is_current(
        &self,
        source: &MonitorSource,
        target: &MonitorProcessTarget,
    ) -> bool {
        self.state.target_is_current(source, target)
    }

    pub fn monitor_process_action(
        &mut self,
        action: MonitorProcessAction,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.state.process_target.clone() else {
            return;
        };
        self.host.close_popovers(&mut *cx);
        let source = self.host.source(&*cx);
        if !self.monitor_target_is_current(&source, &target) {
            self.host.set_status(
                cx,
                i18n("Process action cancelled because the active session changed.").to_string(),
            );
            self.state.process_target = None;
            cx.notify();
            return;
        }
        if !action.permitted(Some(&target)) {
            self.host.set_status(
                cx,
                i18n("Safe process actions are unavailable on this host.").to_string(),
            );
            self.state.process_target = None;
            cx.notify();
            return;
        }
        match action {
            MonitorProcessAction::Terminate | MonitorProcessAction::Kill => {
                let signal = if matches!(action, MonitorProcessAction::Kill) {
                    crate::domain::ProcessSignal::Kill
                } else {
                    crate::domain::ProcessSignal::Terminate
                };
                self.state.pending_signal = Some((target.clone(), signal));
                self.host
                    .ask_process_signal(target, signal, window, &mut *cx);
            }
            _ => {
                if matches!(action, MonitorProcessAction::CopyCommand)
                    && target.remote_lease.is_some()
                {
                    self.request_remote_process_action(
                        target,
                        RemoteProcessAction::CopyCommand,
                        cx,
                    );
                    self.state.process_target = None;
                    cx.notify();
                    return;
                }
                let value = match action {
                    MonitorProcessAction::CopyPid => Ok(target.pid.to_string()),
                    MonitorProcessAction::CopyName => Ok(target.name),
                    MonitorProcessAction::CopyCommand => {
                        crate::domain::process_command_line(target.pid, target.start_ticks)
                    }
                    _ => unreachable!(),
                };
                match value {
                    Ok(text) => {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                        self.host
                            .set_status(cx, "Process information copied".to_string());
                    }
                    Err(err) => self
                        .host
                        .set_status(cx, i18n_args("Copy failed: {err}", &[("err", &err)])),
                }
            }
        }
        self.state.process_target = None;
        cx.notify();
    }

    pub fn request_remote_process_action(
        &mut self,
        target: MonitorProcessTarget,
        action: RemoteProcessAction,
        cx: &mut Context<Self>,
    ) {
        let source = self.host.source(&*cx);
        if !self.monitor_target_is_current(&source, &target) {
            return;
        }
        if self.state.remote.action.is_some() {
            self.host.set_status(
                cx,
                i18n("Remote process action is already running.").to_string(),
            );
            return;
        }
        let Some(lease) = target.remote_lease.clone() else {
            return;
        };
        let guard = lease.clone();
        self.state.remote.action_generation = self.state.remote.action_generation.wrapping_add(1);
        let generation = self.state.remote.action_generation;
        let request =
            term_core::monitor::process_action(lease, target.pid, target.start_ticks, action);
        let result = request.result.clone();
        self.state.remote.action = Some(request);
        self.host
            .set_status(cx, i18n("Remote process action requested.").to_string());
        cx.spawn(async move |weak, cx| {
            let result = result
                .recv()
                .await
                .unwrap_or_else(|_| Err("Remote process worker stopped".into()));
            let _ = weak.update(cx, |panel, cx| {
                let source = panel.host.source(&*cx);
                if panel.state.remote.action_generation != generation
                    || !guard.is_current()
                    || !panel.monitor_target_is_current(&source, &target)
                {
                    return;
                }
                panel.state.remote.action.take();
                let message = match result {
                    Ok(text) if matches!(action, RemoteProcessAction::CopyCommand) => {
                        let command = text.strip_suffix('\n').unwrap_or(&text).to_string();
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(command));
                        i18n("Remote command copied.").to_string()
                    }
                    Ok(_) => i18n("Remote process action completed.").to_string(),
                    Err(error) => i18n_args(
                        "Remote process action failed: {error}",
                        &[("error", &error.to_string())],
                    ),
                };
                panel.host.set_status(cx, message);
                cx.notify();
            });
        })
        .detach();
    }
}

impl Panel {
    pub(crate) fn monitor_format_bytes(value: f64) -> String {
        if value >= 1_073_741_824.0 {
            format!("{:.1} GB", value / 1_073_741_824.0)
        } else if value >= 1_048_576.0 {
            format!("{:.1} MB", value / 1_048_576.0)
        } else if value >= 1024.0 {
            format!("{:.1} KB", value / 1024.0)
        } else {
            format!("{value:.0} B")
        }
    }

    pub(crate) fn monitor_graph(
        first: Vec<f32>,
        second: Vec<f32>,
        first_color: term_theme::ColorRgba,
        second_color: term_theme::ColorRgba,
        bg: term_theme::ColorRgba,
        fixed_scale: Option<f32>,
    ) -> impl gpui::IntoElement {
        let max = fixed_scale
            .unwrap_or_else(|| first.iter().chain(&second).copied().fold(1.0f32, f32::max))
            .max(1.0);
        gpui::div()
            .w_full()
            .h(gpui::px(42.0))
            .flex_shrink_0()
            .bg(term_ui::to_hsla(bg))
            .child(
                gpui::canvas(
                    move |_, _, _| (first, second),
                    move |bounds: gpui::Bounds<gpui::Pixels>,
                          (first, second): (Vec<f32>, Vec<f32>),
                          window: &mut gpui::Window,
                          _| {
                        for (samples, color) in [(first, first_color), (second, second_color)] {
                            if samples.len() < 2 {
                                continue;
                            }
                            let step = bounds.size.width / 59.0;
                            let first_x = bounds.size.width - step * ((samples.len() - 1) as f32);
                            let mut path = gpui::PathBuilder::stroke(gpui::px(1.2));
                            for (i, sample) in samples.iter().enumerate() {
                                let x = bounds.origin.x + first_x + step * i as f32;
                                let y = bounds.origin.y + bounds.size.height
                                    - gpui::px(1.0)
                                    - (bounds.size.height - gpui::px(2.0))
                                        * (sample / max).clamp(0.0, 1.0);
                                if i == 0 {
                                    path.move_to(gpui::point(x, y));
                                } else {
                                    path.line_to(gpui::point(x, y));
                                }
                            }
                            if let Ok(path) = path.build() {
                                window.paint_path(path, term_ui::to_hsla(color));
                            }
                        }
                    },
                )
                .size_full(),
            )
    }
}
