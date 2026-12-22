//! Bounded, serial SFTP queue; explicit retries never overwrite destinations.
use crate::Panel;
use gpui::Context;
use std::collections::VecDeque;
use std::time::Duration;
use term_core::SharedSshLease;
use term_core::sftp::transfer::{self, TransferRequest};
use term_i18n::i18n;

pub(crate) const MAX_QUEUE: usize = 250;

#[derive(Default)]
pub struct RemoteTransferState {
    pub choosing: bool,
    pub active: Option<transfer::TransferHandle>,
    pub chooser_epoch: u64,
    pub drop_epoch: u64,
    pub active_epoch: u64,
    pub pending: VecDeque<TransferItem>,
    pub failures: Vec<FailedTransfer>,
}

#[derive(Clone)]
pub struct TransferItem {
    pub tab: String,
    pub directory: String,
    pub lease: SharedSshLease,
    pub request: TransferRequest,
}

pub struct FailedTransfer {
    pub item: TransferItem,
    pub error: String,
}

impl TransferItem {
    #[must_use]
    pub fn label(&self) -> String {
        match &self.request {
            TransferRequest::Upload { local_file, .. } => local_file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            TransferRequest::Download { remote_file, .. } => remote_file.name.clone(),
            TransferRequest::UploadDirectory {
                local_directory, ..
            } => local_directory
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            TransferRequest::DownloadDirectory { remote_entry, .. } => remote_entry.name.clone(),
        }
    }
}

impl Panel {
    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn start_remote_transfer(
        &mut self,
        tab: String,
        directory: String,
        lease: SharedSshLease,
        request: TransferRequest,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_remote_transfers(tab, directory, lease, vec![request], cx);
    }

    pub(crate) fn enqueue_remote_transfers(
        &mut self,
        tab: String,
        directory: String,
        lease: SharedSshLease,
        requests: Vec<TransferRequest>,
        cx: &mut Context<Self>,
    ) {
        if self.host.is_locked(&*cx)
            || !lease.is_current()
            || requests.is_empty()
            || self.state.remote_transfer.pending.len()
                + requests.len()
                + self.state.remote_transfer.failures.len()
                + usize::from(self.state.remote_transfer.active.is_some())
                > MAX_QUEUE
        {
            self.host.set_status(
                &mut *cx,
                i18n("Transfer queue is full or the SSH session changed.").to_string(),
            );
            cx.notify();
            return;
        }
        self.state
            .remote_transfer
            .pending
            .extend(requests.into_iter().map(|request| TransferItem {
                tab: tab.clone(),
                directory: directory.clone(),
                lease: lease.clone(),
                request,
            }));
        self.start_next_transfer(cx);
    }

    // The More menu follows the local shell, which has no "Retry" item, so this
    // is only exercised by the transfer queue tests today. Failures stay
    // visible in the panel footer until the user starts a new transfer.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn retry_remote_transfer(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(failed) = self.state.remote_transfer.failures.get(index) else {
            return;
        };
        if !failed.item.lease.is_current() {
            self.host.set_status(
                &mut *cx,
                i18n("SSH session changed. Inspect the destination, dismiss this item, and start a new transfer.").to_string(),
            );
            cx.notify();
            return;
        }
        let source = self.host.source(&*cx);
        if self.host.is_locked(&*cx)
            || source.tab_id.as_deref() != Some(failed.item.tab.as_str())
            || self.state.remote.path != failed.item.directory
        {
            self.host.set_status(
                &mut *cx,
                i18n("Return to the original connected SSH folder before retrying.").to_string(),
            );
            cx.notify();
            return;
        }
        if self.state.remote_transfer.pending.len()
            + usize::from(self.state.remote_transfer.active.is_some())
            >= MAX_QUEUE
        {
            self.host.set_status(
                &mut *cx,
                i18n("Transfer queue is full or the SSH session changed.").to_string(),
            );
            cx.notify();
            return;
        }
        let item = self.state.remote_transfer.failures.remove(index).item;
        self.state.remote_transfer.pending.push_back(item);
        self.start_next_transfer(cx);
    }

    fn start_next_transfer(&mut self, cx: &mut Context<Self>) {
        if self.state.remote_transfer.active.is_some() || self.host.is_locked(&*cx) {
            cx.notify();
            return;
        }
        while let Some(item) = self.state.remote_transfer.pending.pop_front() {
            if !item.lease.is_current() {
                self.record_failed_transfer(
                    item,
                    "SSH session changed; no transfer started.".into(),
                );
                continue;
            }
            let handle = transfer::start(item.lease.clone(), item.request.clone());
            let receiver = handle.received.clone();
            self.state.remote_transfer.active = Some(handle);
            self.state.remote_transfer.active_epoch =
                self.state.remote_transfer.active_epoch.wrapping_add(1);
            let active_epoch = self.state.remote_transfer.active_epoch;
            self.host.set_status(
                &mut *cx,
                format!(
                    "{}: {}",
                    i18n("Transfer in progress; cancellation may leave a partial file."),
                    item.label()
                ),
            );
            cx.spawn(async move |weak, cx| {
                let outcome = receiver.recv().await.unwrap_or_else(|_| {
                    Err("Transfer worker stopped; destination may be partial.".into())
                });
                let _ = weak.update(cx, |panel, cx| {
                    panel.state.remote_transfer.active = None;
                    let status = match outcome {
                        Ok(bytes) => format!(
                            "{}: {} ({bytes} bytes)",
                            i18n("Transfer completed"),
                            item.label()
                        ),
                        Err(error) => {
                            let message =
                                format!("{}: {}: {error}", i18n("Transfer failed"), item.label());
                            panel.record_failed_transfer(item.clone(), error);
                            message
                        }
                    };
                    panel.host.set_status(&mut *cx, status);
                    let source = panel.host.source(&*cx);
                    if panel.state.remote_transfer.pending.is_empty()
                        && source.tab_id.as_deref() == Some(item.tab.as_str())
                        && panel.state.remote.path == item.directory
                        && panel
                            .state
                            .remote
                            .lease
                            .as_ref()
                            .is_some_and(SharedSshLease::is_current)
                    {
                        panel.request_remote_filer(item.directory.clone(), cx);
                    }
                    panel.start_next_transfer(cx);
                });
            })
            .detach();
            cx.spawn(async move |weak, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    if !weak
                        .update(cx, |panel, cx| {
                            let active = panel.state.remote_transfer.active.is_some()
                                && panel.state.remote_transfer.active_epoch == active_epoch;
                            if active {
                                cx.notify();
                            }
                            active
                        })
                        .unwrap_or(false)
                    {
                        break;
                    }
                }
            })
            .detach();
            cx.notify();
            return;
        }
        cx.notify();
    }

    fn record_failed_transfer(&mut self, item: TransferItem, error: String) {
        // Enqueue reserves one slot for each pending/active/failed item.
        debug_assert!(self.state.remote_transfer.failures.len() < MAX_QUEUE);
        self.state
            .remote_transfer
            .failures
            .push(FailedTransfer { item, error });
    }
}
