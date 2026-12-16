//! Bounded, serial SFTP queue; explicit retries never overwrite destinations.
use super::*;
use metroterm_session::{
    SharedSshLease,
    sftp::transfer::{self, TransferRequest},
};

const MAX_QUEUE: usize = 250;
#[derive(Clone)]
pub(in crate::shell) struct TransferItem {
    pub(in crate::shell) tab: String,
    pub(in crate::shell) directory: String,
    pub(in crate::shell) lease: SharedSshLease,
    pub(in crate::shell) request: TransferRequest,
}
pub(in crate::shell) struct FailedTransfer {
    pub(in crate::shell) item: TransferItem,
    pub(in crate::shell) error: String,
}
impl TransferItem {
    pub(in crate::shell) fn label(&self) -> String {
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
impl Workbench {
    #[cfg(test)]
    pub(in crate::shell) fn start_remote_transfer(
        &mut self,
        tab: String,
        directory: String,
        lease: SharedSshLease,
        request: TransferRequest,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_remote_transfers(tab, directory, lease, vec![request], cx);
    }
    pub(in crate::shell) fn enqueue_remote_transfers(
        &mut self,
        tab: String,
        directory: String,
        lease: SharedSshLease,
        requests: Vec<TransferRequest>,
        cx: &mut Context<Self>,
    ) {
        if self.lock_view.is_some()
            || !lease.is_current()
            || requests.is_empty()
            || self.remote_transfer.pending.len()
                + requests.len()
                + self.remote_transfer.failures.len()
                + usize::from(self.remote_transfer.active.is_some())
                > MAX_QUEUE
        {
            self.status_message =
                tr("Transfer queue is full or the SSH session changed.").to_owned();
            cx.notify();
            return;
        }
        self.remote_transfer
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
    pub(in crate::shell) fn retry_remote_transfer(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(failed) = self.remote_transfer.failures.get(index) else {
            return;
        };
        if !failed.item.lease.is_current() {
            self.status_message = tr("SSH session changed. Inspect the destination, dismiss this item, and start a new transfer.").to_owned();
            cx.notify();
            return;
        }
        if self.lock_view.is_some()
            || self.current_filer_tab() != Some(failed.item.tab.as_str())
            || self.remote_filer.path != failed.item.directory
        {
            self.status_message =
                tr("Return to the original connected SSH folder before retrying.").to_owned();
            cx.notify();
            return;
        }
        if self.remote_transfer.pending.len() + usize::from(self.remote_transfer.active.is_some())
            >= MAX_QUEUE
        {
            self.status_message =
                tr("Transfer queue is full or the SSH session changed.").to_owned();
            cx.notify();
            return;
        }
        let item = self.remote_transfer.failures.remove(index).item;
        self.remote_transfer.pending.push_back(item);
        self.start_next_transfer(cx);
    }
    fn start_next_transfer(&mut self, cx: &mut Context<Self>) {
        if self.remote_transfer.active.is_some() || self.lock_view.is_some() {
            cx.notify();
            return;
        }
        while let Some(item) = self.remote_transfer.pending.pop_front() {
            if !item.lease.is_current() {
                self.record_failed_transfer(
                    item,
                    "SSH session changed; no transfer started.".into(),
                );
                continue;
            }
            let handle = transfer::start(item.lease.clone(), item.request.clone());
            let receiver = handle.received.clone();
            self.remote_transfer.active = Some(handle);
            self.remote_transfer.active_epoch = self.remote_transfer.active_epoch.wrapping_add(1);
            let active_epoch = self.remote_transfer.active_epoch;
            self.status_message = format!(
                "{}: {}",
                tr("Transfer in progress; cancellation may leave a partial file."),
                item.label()
            );
            cx.spawn(async move |weak, cx| {
                let outcome = receiver.recv().await.unwrap_or_else(|_| {
                    Err("Transfer worker stopped; destination may be partial.".into())
                });
                let _ = weak.update(cx, |this, cx| {
                    this.remote_transfer.active = None;
                    match outcome {
                        Ok(bytes) => {
                            this.status_message = format!(
                                "{}: {} ({bytes} bytes)",
                                tr("Transfer completed"),
                                item.label()
                            )
                        }
                        Err(error) => {
                            this.status_message =
                                format!("{}: {}: {error}", tr("Transfer failed"), item.label());
                            this.record_failed_transfer(item.clone(), error);
                        }
                    }
                    if this.remote_transfer.pending.is_empty()
                        && this.current_filer_tab() == Some(item.tab.as_str())
                        && this.remote_filer.path == item.directory
                        && this
                            .remote_filer
                            .lease
                            .as_ref()
                            .is_some_and(SharedSshLease::is_current)
                    {
                        this.request_remote_filer(item.directory.clone(), cx);
                    }
                    this.start_next_transfer(cx);
                });
            })
            .detach();
            cx.spawn(async move |weak, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    if !weak
                        .update(cx, |this, cx| {
                            let active = this.remote_transfer.active.is_some()
                                && this.remote_transfer.active_epoch == active_epoch;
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
        debug_assert!(self.remote_transfer.failures.len() < MAX_QUEUE);
        self.remote_transfer
            .failures
            .push(FailedTransfer { item, error });
    }
}
