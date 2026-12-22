//! Confirmation and lifecycle for remote batch operations.
use crate::Panel;
use crate::remote::RemotePending;
use crate::state::{FilerOperation, FilesField};
use gpui::{Context, Window};
use term_core::sftp::batch::{self, RemoteBatchAction};
use term_i18n::i18n;

impl Panel {
    #[must_use]
    pub fn remote_batch_count(&self) -> usize {
        self.state
            .remote
            .pending
            .as_ref()
            .map_or(0, |p| p.items.len())
    }

    pub fn cancel_remote_batch(&mut self) {
        self.state.remote.pending = None;
    }

    pub fn begin_remote_batch(
        &mut self,
        op: FilerOperation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.batch_in_progress
            || self.state.remote.loading
            || self.state.remote.selected.is_empty()
        {
            return;
        }
        let source = self.host.source(&*cx);
        let Some(tab_id) = source.tab_id.clone() else {
            return;
        };
        if !source.is_ssh || self.state.remote.tab_id.as_deref() != Some(tab_id.as_str()) {
            return;
        }
        let Some(lease) = source.ssh_lease.clone() else {
            return;
        };
        let mut items: Vec<_> = self
            .state
            .remote
            .entries
            .iter()
            .filter(|e| self.state.remote.selected.contains(&e.name))
            .cloned()
            .collect();
        if items.len() != self.state.remote.selected.len() || items.is_empty() {
            return;
        }
        items.sort_by(|a, b| a.name.cmp(&b.name));
        self.state.remote.pending = Some(RemotePending {
            tab_id,
            directory: self.state.remote.path.clone(),
            items,
            lease,
        });
        self.state.operation = Some(op);
        self.state.operation_text.clear();
        self.host.set_status(&mut *cx, String::new());
        self.active_field = if op == FilerOperation::Delete {
            FilesField::None
        } else {
            FilesField::Operation
        };
        self.edit_anchor = 0;
        self.edit_cursor = 0;
        self.ime_marked = None;
        self.caret_on = true;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub fn submit_remote_batch(&mut self, cx: &mut Context<Self>) {
        let Some(op) = self.state.operation else {
            return;
        };
        if self.state.remote.pending.is_none() {
            return;
        }
        let source = self.host.source(&*cx);
        let valid = source.tab_id.as_deref()
            == self
                .state
                .remote
                .pending
                .as_ref()
                .map(|p| p.tab_id.as_str())
            && self.state.remote.path
                == self
                    .state
                    .remote
                    .pending
                    .as_ref()
                    .map(|p| p.directory.as_str())
                    .unwrap_or_default()
            && self
                .state
                .remote
                .pending
                .as_ref()
                .is_some_and(|p| p.lease.is_current());
        if !valid {
            self.state.operation = None;
            self.state.remote.pending = None;
            self.active_field = FilesField::None;
            self.host.set_status(
                &mut *cx,
                i18n("File operation cancelled because the active terminal changed.").to_string(),
            );
            cx.notify();
            return;
        }
        let input = self.state.operation_text.trim().to_string();
        let action = match op {
            FilerOperation::Delete => RemoteBatchAction::Delete,
            FilerOperation::Copy | FilerOperation::Move if !input.is_empty() => {
                if op == FilerOperation::Copy {
                    RemoteBatchAction::Copy {
                        destination: input.clone(),
                    }
                } else {
                    RemoteBatchAction::Move {
                        destination: input.clone(),
                    }
                }
            }
            FilerOperation::Permissions => {
                let mode = u32::from_str_radix(&input, 8)
                    .ok()
                    .filter(|m| *m <= 0o777 && !input.is_empty() && input.len() <= 3);
                let Some(mode) = mode else {
                    self.host.set_status(
                        &mut *cx,
                        format!(
                            "{}: {}",
                            i18n("File operation failed"),
                            i18n("Enter an octal mode from 000 to 777.")
                        ),
                    );
                    cx.notify();
                    return;
                };
                RemoteBatchAction::Permissions { mode }
            }
            _ => {
                self.host.set_status(
                    &mut *cx,
                    format!(
                        "{}: {}",
                        i18n("File operation failed"),
                        i18n("Enter a destination folder path.")
                    ),
                );
                cx.notify();
                return;
            }
        };
        let Some(pending) = self.state.remote.pending.take() else {
            return;
        };
        let id = pending.tab_id;
        let directory = pending.directory;
        self.state.operation = None;
        self.active_field = FilesField::None;
        self.state.batch_in_progress = true;
        self.host
            .set_status(&mut *cx, i18n("File batch in progress...").to_string());
        let receiver = batch::execute(pending.lease, directory.clone(), pending.items, action);
        cx.spawn(async move |weak, cx| {
            let outcome = receiver.recv().await.unwrap_or_else(|_| {
                Err("SFTP worker stopped; remote results may be incomplete.".into())
            });
            let _ = weak.update(cx, |panel, cx| {
                panel.state.batch_in_progress = false;
                let message = match outcome {
                    Ok(result) if result.failures.is_empty() => {
                        format!("{}: {}", i18n("File operation completed"), result.completed)
                    }
                    Ok(result) => format!(
                        "{}: {} completed, {} failed: {}",
                        i18n("File operation failed"),
                        result.completed,
                        result.failures.len(),
                        result.failures.join("; ")
                    ),
                    Err(error) => format!("{}: {error}", i18n("File operation failed")),
                };
                panel.host.set_status(&mut *cx, message);
                let source = panel.host.source(&*cx);
                if source.tab_id.as_deref() == Some(id.as_str())
                    && panel.state.remote.path == directory
                    && panel
                        .state
                        .remote
                        .lease
                        .as_ref()
                        .is_some_and(|lease| lease.is_current())
                {
                    panel.state.remote.selected.clear();
                    panel.state.remote.anchor = None;
                    panel.request_remote_filer(directory, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
