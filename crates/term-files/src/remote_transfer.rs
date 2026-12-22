//! File picker and cancellation for the SFTP transfer queue.
use crate::Panel;
use gpui::Context;
use term_core::SharedSshLease;
use term_core::sftp::RemoteEntry;
use term_core::sftp::transfer::TransferRequest;
use term_i18n::i18n;

impl Panel {
    pub fn cancel_remote_transfer(&mut self) {
        self.state.remote_transfer.chooser_epoch =
            self.state.remote_transfer.chooser_epoch.wrapping_add(1);
        self.state.remote_transfer.drop_epoch =
            self.state.remote_transfer.drop_epoch.wrapping_add(1);
        self.state.remote_transfer.choosing = false;
        self.state.remote_transfer.pending.clear();
        if let Some(handle) = &self.state.remote_transfer.active {
            handle.cancel();
        }
    }

    pub fn choose_remote_transfer(
        &mut self,
        upload: bool,
        upload_directory: bool,
        cx: &mut Context<Self>,
    ) {
        let source = self.host.source(&*cx);
        if self.state.remote_transfer.choosing
            || self.state.remote.loading
            || self.host.is_locked(&*cx)
        {
            return;
        }
        let Some(tab) = source.tab_id.clone() else {
            return;
        };
        if self.state.remote.tab_id.as_deref() != Some(tab.as_str()) {
            return;
        }
        if !self
            .state
            .remote
            .lease
            .as_ref()
            .is_some_and(SharedSshLease::is_current)
        {
            return;
        }
        let Some(lease) = source.ssh_lease.filter(SharedSshLease::is_current) else {
            return;
        };
        let directory = self.state.remote.path.clone();
        let generation = self.state.remote.generation();
        let remote: Vec<RemoteEntry> = if upload {
            Vec::new()
        } else {
            let selected: Vec<_> = self
                .state
                .remote
                .entries
                .iter()
                .filter(|item| self.state.remote.selected.contains(&item.name))
                .cloned()
                .collect();
            if selected.is_empty()
                || selected.len() > 250
                || selected
                    .iter()
                    .any(|item| !(item.regular || item.directory) || item.symlink)
            {
                self.host.set_status(
                    &mut *cx,
                    i18n("Select up to 250 remote files or folders to download.").to_string(),
                );
                cx.notify();
                return;
            }
            selected
        };
        self.state.remote_transfer.choosing = true;
        self.state.remote_transfer.chooser_epoch =
            self.state.remote_transfer.chooser_epoch.wrapping_add(1);
        let epoch = self.state.remote_transfer.chooser_epoch;
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: upload && !upload_directory,
            directories: !upload || upload_directory,
            multiple: upload && !upload_directory,
            prompt: Some(
                i18n(if upload_directory {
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
                                    crate::picker::choose_upload_with_zenity()
                                } else {
                                    crate::picker::choose_directory_with_zenity()
                                        .map(|dir| dir.map(|p| vec![p]))
                                }
                            })
                            .await
                    }
                    #[cfg(not(target_os = "linux"))]
                    {
                        Err("Could not open the system file picker".to_string())
                    }
                }
                Err(_) => Err("The file picker closed unexpectedly".to_string()),
            };
            let _ = weak.update(cx, |panel, cx| {
                if panel.state.remote_transfer.chooser_epoch != epoch {
                    return;
                }
                panel.state.remote_transfer.choosing = false;
                let source = panel.host.source(&*cx);
                if panel.host.is_locked(&*cx)
                    || source.tab_id.as_deref() != Some(tab.as_str())
                    || panel.state.remote.tab_id.as_deref() != Some(tab.as_str())
                    || panel.state.remote.path != directory
                    || panel.state.remote.generation() != generation
                    || !lease.is_current()
                {
                    panel.host.set_status(
                        &mut *cx,
                        i18n(
                            "File operation cancelled because the active terminal or folder changed.",
                        )
                        .to_string(),
                    );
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
                            let local_directory = paths
                                .first()
                                .cloned()
                                .unwrap_or_default();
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
                        panel.enqueue_remote_transfers(tab, directory, lease, requests, cx);
                    }
                    Ok(_) => cx.notify(),
                    Err(error) => {
                        panel.host.set_status(
                            &mut *cx,
                            format!("{}: {error}", i18n("File operation failed")),
                        );
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The OS offers local paths only; classify off the UI thread, and capture
    /// the SSH tab/directory/generation before launching the blocking metadata work.
    pub fn drop_remote_upload(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        let source = self.host.source(&*cx);
        if paths.is_empty()
            || paths.len() > 250
            || self.host.is_locked(&*cx)
            || self.state.remote.loading
        {
            return;
        }
        let Some(tab) = source.tab_id.clone() else {
            return;
        };
        if self.state.remote.tab_id.as_deref() != Some(tab.as_str())
            || !self
                .state
                .remote
                .lease
                .as_ref()
                .is_some_and(SharedSshLease::is_current)
        {
            return;
        }
        let Some(lease) = source.ssh_lease.filter(SharedSshLease::is_current) else {
            return;
        };
        let directory = self.state.remote.path.clone();
        let generation = self.state.remote.generation();
        self.state.remote_transfer.drop_epoch =
            self.state.remote_transfer.drop_epoch.wrapping_add(1);
        let drop_epoch = self.state.remote_transfer.drop_epoch;
        cx.spawn(async move |weak, cx| {
            let target = directory.clone();
            let requests = cx
                .background_executor()
                .spawn(async move {
                    let mut requests = Vec::with_capacity(paths.len());
                    for path in paths {
                        let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
                        if meta.file_type().is_symlink() || !(meta.is_file() || meta.is_dir()) {
                            return Err("Dropped paths must be regular files or directories, not links or special files.".to_string());
                        }
                        #[cfg(windows)]
                        {
                            use std::os::windows::fs::MetadataExt;
                            if meta.file_attributes() & 0x400 != 0 {
                                return Err("Dropped paths must not be reparse points.".to_string());
                            }
                        }
                        requests.push(if meta.is_dir() {
                            TransferRequest::UploadDirectory {
                                local_directory: path,
                                remote_directory: target.clone(),
                            }
                        } else {
                            TransferRequest::Upload {
                                local_file: path,
                                remote_directory: target.clone(),
                            }
                        });
                    }
                    Ok(requests)
                })
                .await;
            let _ = weak.update(cx, |panel, cx| {
                let source = panel.host.source(&*cx);
                if panel.state.remote_transfer.drop_epoch != drop_epoch
                    || panel.host.is_locked(&*cx)
                    || source.tab_id.as_deref() != Some(tab.as_str())
                    || panel.state.remote.tab_id.as_deref() != Some(tab.as_str())
                    || panel.state.remote.path != directory
                    || panel.state.remote.generation() != generation
                    || !lease.is_current()
                {
                    panel.host.set_status(
                        &mut *cx,
                        i18n(
                            "File operation cancelled because the active terminal or folder changed.",
                        )
                        .to_string(),
                    );
                    cx.notify();
                    return;
                }
                match requests {
                    Ok(requests) => {
                        panel.enqueue_remote_transfers(tab, directory, lease, requests, cx)
                    }
                    Err(error) => {
                        panel.host.set_status(
                            &mut *cx,
                            format!("{}: {error}", i18n("Transfer failed")),
                        );
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}
