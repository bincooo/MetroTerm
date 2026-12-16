//! Bounded, cancellable Sender execution tied to exact session generations.
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

impl Workbench {
    fn owns_sender_run(&self, token: &Arc<AtomicBool>) -> bool {
        self.lock_view.is_none()
            && (self.sender.owns_run(token)
                || self
                    .windows
                    .iter()
                    .filter_map(|window| window.state.as_ref())
                    .any(|state| state.sender.owns_run(token)))
    }

    pub(in crate::shell) fn insert_sender_paths(
        &mut self,
        paths: &gpui::ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lock_view.is_some() {
            return;
        }
        let windows_local = cfg!(windows)
            && self
                .tabs
                .get(self.active_tab_idx)
                .is_some_and(|tab| tab.profile.transport == TransportKind::Local);
        let Ok(quoted) = metroterm_terminal::path_drop::format_paths(paths.paths(), windows_local)
        else {
            self.status_message = tr("File paths could not be added to Sender.").to_owned();
            cx.notify();
            return;
        };
        let quoted = quoted.trim_end_matches(' ');
        let (a, b) = self.edit_selection(ActiveTextInput::SenderEditor, &self.sender.buffer);
        let (lo, hi) = (a.min(b), a.max(b));
        if self
            .sender
            .buffer
            .len()
            .saturating_sub(hi - lo)
            .saturating_add(quoted.len())
            > metroterm_sender::MAX_SENDER_BUFFER_BYTES
        {
            self.status_message = tr("Selection was not added: Sender limit is 1 MiB.").to_owned();
            cx.notify();
            return;
        }
        self.sender.buffer.replace_range(lo..hi, quoted);
        self.sender_cursor = lo + quoted.len();
        self.active_input = ActiveTextInput::SenderEditor;
        self.edit_field = ActiveTextInput::SenderEditor;
        self.edit_cursor = self.sender_cursor;
        self.edit_anchor = self.sender_cursor;
        self.ime_marked = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub fn dispatch_sender(&mut self, cx: &mut Context<Self>) {
        if self.lock_view.is_some() {
            return;
        }
        self.commit_number_edit(cx);
        let active_id = self.tabs.get(self.active_tab_idx).map(|t| t.id.as_str());
        let open_ids: Vec<String> = self.tabs.iter().map(|t| t.id.clone()).collect();
        let plan = match self.sender.build_plan(active_id, &open_ids) {
            Ok(plan) => plan,
            Err(error) => {
                self.status_message = tr(&error.to_string()).to_owned();
                cx.notify();
                return;
            }
        };
        let targets = plan
            .target_tab_ids
            .iter()
            .map(|id| {
                self.tabs
                    .iter()
                    .find(|tab| &tab.id == id)
                    .and_then(|tab| tab.primary_view.read(cx).session.input_lease())
            })
            .collect::<Option<Vec<_>>>();
        let Some(targets) = targets else {
            self.status_message =
                tr("Sender needs all selected sessions to be connected.").to_owned();
            cx.notify();
            return;
        };
        let token = self.sender.start_run();
        self.status_message = tr("Sender is running.").to_owned();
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
                    .read_with(cx, |this, _| this.owns_sender_run(&token))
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
            let _ = weak.update(cx, |this, cx| {
                let active = this.sender.finish_run(&token);
                let mut finished = active;
                if !active {
                    for state in this
                        .windows
                        .iter_mut()
                        .filter_map(|window| window.state.as_mut())
                    {
                        if state.sender.finish_run(&token) {
                            finished = true;
                            break;
                        }
                    }
                }
                if finished {
                    this.status_message = tr(if failed {
                        "Sender stopped: a target changed or its input queue is full."
                    } else if cancelled {
                        "Sender stopped; remaining input was cancelled."
                    } else {
                        "Sender finished."
                    })
                    .to_owned();
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
