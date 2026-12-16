//! File picker and cancellation for the SFTP transfer queue.
use super::*;
use metroterm_session::{
    SharedSshLease,
    sftp::{
        RemoteEntry,
        transfer::{TransferHandle, TransferRequest},
    },
};

#[derive(Default)]
pub(in crate::shell) struct RemoteTransferState {
    pub(in crate::shell) choosing: bool,
    pub(in crate::shell) active: Option<TransferHandle>,
    pub(in crate::shell) chooser_epoch: u64,
    pub(in crate::shell) drop_epoch: u64,
    pub(in crate::shell) active_epoch: u64,
    pub(in crate::shell) pending:
        std::collections::VecDeque<super::remote_transfer_queue::TransferItem>,
    pub(in crate::shell) failures: Vec<super::remote_transfer_queue::FailedTransfer>,
}

impl Workbench {
    pub(in crate::shell) fn cancel_remote_transfer(&mut self) {
        self.remote_transfer.chooser_epoch = self.remote_transfer.chooser_epoch.wrapping_add(1);
        self.remote_transfer.drop_epoch = self.remote_transfer.drop_epoch.wrapping_add(1);
        self.remote_transfer.choosing = false;
        self.remote_transfer.pending.clear();
        if let Some(handle) = &self.remote_transfer.active {
            handle.cancel();
        }
    }

    pub(in crate::shell) fn choose_remote_transfer(
        &mut self,
        upload: bool,
        upload_directory: bool,
        cx: &mut Context<Self>,
    ) {
        if self.remote_transfer.choosing || self.remote_filer.loading || self.lock_view.is_some() {
            return;
        }
        let Some(tab) = self.current_filer_tab().map(str::to_owned) else {
            return;
        };
        if self.remote_filer.tab_id.as_deref() != Some(tab.as_str()) {
            return;
        }
        if !self
            .remote_filer
            .lease
            .as_ref()
            .is_some_and(SharedSshLease::is_current)
        {
            return;
        }
        let Some(lease) = self
            .tabs
            .get(self.active_tab_idx)
            .and_then(|tab| tab.primary_view.read(cx).session.shared_ssh())
        else {
            return;
        };
        let directory = self.remote_filer.path.clone();
        let generation = self.remote_filer.generation();
        let remote: Vec<RemoteEntry> = if upload {
            Vec::new()
        } else {
            let selected: Vec<_> = self
                .remote_filer
                .entries
                .iter()
                .filter(|item| self.remote_filer.selected.contains(&item.name))
                .cloned()
                .collect();
            if selected.is_empty()
                || selected.len() > 250
                || selected
                    .iter()
                    .any(|item| !(item.regular || item.directory) || item.symlink)
            {
                self.status_message =
                    tr("Select up to 250 remote files or folders to download.").to_owned();
                cx.notify();
                return;
            }
            selected
        };
        self.remote_transfer.choosing = true;
        self.remote_transfer.chooser_epoch = self.remote_transfer.chooser_epoch.wrapping_add(1);
        let epoch = self.remote_transfer.chooser_epoch;
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: upload && !upload_directory,
            directories: !upload || upload_directory,
            multiple: upload && !upload_directory,
            prompt: Some(
                tr(if upload_directory {
                    "Choose a folder to upload"
                } else if upload {
                    "Choose files to upload"
                } else {
                    "Choose a download folder"
                })
                .into(),
            ),
        });
        cx.spawn(async move |weak, cx| {
            let chosen: Result<Option<Vec<std::path::PathBuf>>, String> = match picker.await {
                Ok(Ok(paths)) => Ok(paths),
                Ok(Err(_)) => {
                    #[cfg(target_os = "linux")]
                    {
                        cx.background_executor()
                            .spawn(async move {
                                if upload && !upload_directory {
                                    choose_upload_with_zenity()
                                } else {
                                    choose_directory_with_zenity().map(|dir| dir.map(|p| vec![p]))
                                }
                            })
                            .await
                    }
                    #[cfg(not(target_os = "linux"))]
                    {
                        Err("Could not open the system file picker".to_owned())
                    }
                }
                Err(_) => Err("The file picker closed unexpectedly".to_owned()),
            };
            let _ = weak.update(cx, |this, cx| {
                if this.remote_transfer.chooser_epoch != epoch {
                    return;
                }
                this.remote_transfer.choosing = false;
                if this.lock_view.is_some()
                    || this.current_filer_tab() != Some(tab.as_str())
                    || this.remote_filer.tab_id.as_deref() != Some(tab.as_str())
                    || this.remote_filer.path != directory
                    || this.remote_filer.generation() != generation
                    || !lease.is_current()
                {
                    this.status_message = tr(
                        "File operation cancelled because the active terminal or folder changed.",
                    )
                    .to_owned();
                    cx.notify();
                    return;
                }
                match chosen {
                    Ok(Some(paths)) if !paths.is_empty() => {
                        let requests: Vec<_> = if upload_directory {
                            paths
                                .into_iter()
                                .map(|local_directory| TransferRequest::UploadDirectory {
                                    local_directory,
                                    remote_directory: directory.clone(),
                                })
                                .collect()
                        } else if upload {
                            paths
                                .into_iter()
                                .map(|local_file| TransferRequest::Upload {
                                    local_file,
                                    remote_directory: directory.clone(),
                                })
                                .collect()
                        } else {
                            let local_directory = paths[0].clone();
                            remote
                                .into_iter()
                                .map(|remote_file| {
                                    if remote_file.directory {
                                        TransferRequest::DownloadDirectory {
                                            remote_directory: directory.clone(),
                                            remote_entry: remote_file,
                                            local_directory: local_directory.clone(),
                                        }
                                    } else {
                                        TransferRequest::Download {
                                            remote_directory: directory.clone(),
                                            remote_file,
                                            local_directory: local_directory.clone(),
                                        }
                                    }
                                })
                                .collect()
                        };
                        this.enqueue_remote_transfers(tab, directory, lease, requests, cx);
                    }
                    Ok(_) => cx.notify(),
                    Err(error) => {
                        this.status_message = format!("{}: {error}", tr("File operation failed"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }
}

impl Workbench {
    /// The OS offers local paths only; classify off the UI thread, and capture
    /// the SSH tab/directory/generation before launching the blocking metadata work.
    pub(in crate::shell) fn drop_remote_upload(
        &mut self,
        paths: Vec<std::path::PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty()
            || paths.len() > 250
            || self.lock_view.is_some()
            || self.remote_filer.loading
        {
            return;
        }
        let Some(tab) = self.current_filer_tab().map(str::to_owned) else {
            return;
        };
        if self.remote_filer.tab_id.as_deref() != Some(tab.as_str())
            || !self
                .remote_filer
                .lease
                .as_ref()
                .is_some_and(SharedSshLease::is_current)
        {
            return;
        }
        let Some(lease) = self
            .tabs
            .get(self.active_tab_idx)
            .and_then(|tab| tab.primary_view.read(cx).session.shared_ssh())
        else {
            return;
        };
        let directory = self.remote_filer.path.clone();
        let generation = self.remote_filer.generation();
        self.remote_transfer.drop_epoch = self.remote_transfer.drop_epoch.wrapping_add(1);
        let drop_epoch = self.remote_transfer.drop_epoch;
        cx.spawn(async move |weak, cx| {
            let target = directory.clone();
            let requests = cx.background_executor().spawn(async move {
                let mut requests = Vec::with_capacity(paths.len());
                for path in paths {
                    let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
                    if meta.file_type().is_symlink() || !(meta.is_file() || meta.is_dir()) { return Err("Dropped paths must be regular files or directories, not links or special files.".to_owned()); }
                    #[cfg(windows)] { use std::os::windows::fs::MetadataExt; if meta.file_attributes() & 0x400 != 0 { return Err("Dropped paths must not be reparse points.".to_owned()); } }
                    requests.push(if meta.is_dir() { TransferRequest::UploadDirectory { local_directory: path, remote_directory: target.clone() } } else { TransferRequest::Upload { local_file: path, remote_directory: target.clone() } });
                }
                Ok(requests)
            }).await;
            let _ = weak.update(cx, |this, cx| {
                if this.remote_transfer.drop_epoch != drop_epoch || this.lock_view.is_some() || this.current_filer_tab() != Some(tab.as_str()) || this.remote_filer.tab_id.as_deref() != Some(tab.as_str()) || this.remote_filer.path != directory || this.remote_filer.generation() != generation || !lease.is_current() {
                    this.status_message = tr("File operation cancelled because the active terminal or folder changed.").to_owned(); cx.notify(); return;
                }
                match requests {
                    Ok(requests) => this.enqueue_remote_transfers(tab, directory, lease, requests, cx),
                    Err(error) => { this.status_message = format!("{}: {error}", tr("Transfer failed")); cx.notify(); }
                }
            });
        }).detach();
    }
}
