//! Confirmation and lifecycle for remote batch operations.
use super::*;
use metroterm_session::sftp::{
    RemoteEntry,
    batch::{self, RemoteBatchAction},
};

pub(in crate::shell) struct RemotePending {
    tab_id: String,
    directory: String,
    items: Vec<RemoteEntry>,
    lease: metroterm_session::SharedSshLease,
}

impl Workbench {
    pub(in crate::shell) fn remote_batch_pending(&self) -> bool {
        self.remote_filer.pending.is_some()
    }
    pub(in crate::shell) fn remote_batch_count(&self) -> usize {
        self.remote_filer
            .pending
            .as_ref()
            .map_or(0, |p| p.items.len())
    }
    pub(in crate::shell) fn cancel_remote_batch(&mut self) {
        self.remote_filer.pending = None;
    }

    pub(in crate::shell) fn begin_remote_batch(
        &mut self,
        op: FilerOperation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.filer_batch_in_progress
            || self.remote_filer.loading
            || self.remote_filer.selected.is_empty()
        {
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            return;
        };
        if tab.profile.transport != TransportKind::Ssh
            || self.remote_filer.tab_id.as_deref() != Some(tab.id.as_str())
        {
            return;
        }
        let Some(lease) = tab.primary_view.read(cx).session.shared_ssh() else {
            return;
        };
        let mut items: Vec<_> = self
            .remote_filer
            .entries
            .iter()
            .filter(|e| self.remote_filer.selected.contains(&e.name))
            .cloned()
            .collect();
        if items.len() != self.remote_filer.selected.len() || items.is_empty() {
            return;
        }
        items.sort_by(|a, b| a.name.cmp(&b.name));
        self.remote_filer.pending = Some(RemotePending {
            tab_id: tab.id.clone(),
            directory: self.remote_filer.path.clone(),
            items,
            lease,
        });
        self.filer_operation = Some(op);
        self.filer_operation_text.clear();
        self.status_message.clear();
        self.active_input = if op == FilerOperation::Delete {
            ActiveTextInput::None
        } else {
            ActiveTextInput::FilerOperation
        };
        self.edit_field = ActiveTextInput::None;
        self.input_caret_on = true;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(in crate::shell) fn submit_remote_batch(&mut self, cx: &mut Context<Self>) {
        let Some(op) = self.filer_operation else {
            return;
        };
        let Some(pending) = self.remote_filer.pending.as_ref() else {
            return;
        };
        if self.current_filer_tab() != Some(pending.tab_id.as_str())
            || self.remote_filer.path != pending.directory
            || !pending.lease.is_current()
        {
            self.filer_operation = None;
            self.remote_filer.pending = None;
            self.active_input = ActiveTextInput::None;
            self.status_message =
                tr("File operation cancelled because the active terminal changed.").to_owned();
            cx.notify();
            return;
        }
        let input = self.filer_operation_text.trim();
        let action = match op {
            FilerOperation::Delete => RemoteBatchAction::Delete,
            FilerOperation::Copy | FilerOperation::Move if !input.is_empty() => {
                if op == FilerOperation::Copy {
                    RemoteBatchAction::Copy {
                        destination: input.to_owned(),
                    }
                } else {
                    RemoteBatchAction::Move {
                        destination: input.to_owned(),
                    }
                }
            }
            FilerOperation::Permissions => {
                let mode = u32::from_str_radix(input, 8)
                    .ok()
                    .filter(|m| *m <= 0o777 && !input.is_empty() && input.len() <= 3);
                let Some(mode) = mode else {
                    self.status_message = format!(
                        "{}: {}",
                        tr("File operation failed"),
                        tr("Enter an octal mode from 000 to 777.")
                    );
                    cx.notify();
                    return;
                };
                RemoteBatchAction::Permissions { mode }
            }
            _ => {
                self.status_message = format!(
                    "{}: {}",
                    tr("File operation failed"),
                    tr("Enter a destination folder path.")
                );
                cx.notify();
                return;
            }
        };
        let pending = self
            .remote_filer
            .pending
            .take()
            .expect("checked pending operation");
        let id = pending.tab_id;
        let directory = pending.directory;
        self.filer_operation = None;
        self.active_input = ActiveTextInput::None;
        self.filer_batch_in_progress = true;
        self.status_message = tr("File batch in progress...").to_owned();
        let receiver = batch::execute(pending.lease, directory.clone(), pending.items, action);
        cx.spawn(async move |weak, cx| {
            let outcome = receiver.recv().await.unwrap_or_else(|_| {
                Err("SFTP worker stopped; remote results may be incomplete.".into())
            });
            let _ = weak.update(cx, |this, cx| {
                this.filer_batch_in_progress = false;
                let message = match outcome {
                    Ok(result) if result.failures.is_empty() => {
                        format!("{}: {}", tr("File operation completed"), result.completed)
                    }
                    Ok(result) => format!(
                        "{}: {} completed, {} failed: {}",
                        tr("File operation failed"),
                        result.completed,
                        result.failures.len(),
                        result.failures.join("; ")
                    ),
                    Err(error) => format!("{}: {error}", tr("File operation failed")),
                };
                if this.current_filer_tab() == Some(id.as_str())
                    && this.remote_filer.path == directory
                    && this
                        .remote_filer
                        .lease
                        .as_ref()
                        .is_some_and(|lease| lease.is_current())
                {
                    this.remote_filer.selected.clear();
                    this.remote_filer.anchor = None;
                    this.request_remote_filer(directory, cx);
                }
                this.status_message = message;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
