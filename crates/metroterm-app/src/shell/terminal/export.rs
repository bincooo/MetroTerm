use super::*;

impl Workbench {
    // Capture exactly what the user requested before opening the system picker;
    // a later tab change must not silently switch the source of an export.
    pub(in crate::shell) fn save_terminal_text(
        &mut self,
        kind: ExportKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.save_in_progress {
            self.status_message = tr("A save operation is already in progress.").to_owned();
            cx.notify();
            return;
        }
        let Some(parent_window) = window.window_handle().downcast::<Workbench>() else {
            return;
        };
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            return;
        };
        let view = tab.primary_view.read(cx);
        let mut capture = None;
        let content = match kind {
            ExportKind::Selection => {
                let Some(text) = view.selected_text() else {
                    self.status_message = tr("No text selected; nothing was saved.").to_owned();
                    cx.notify();
                    return;
                };
                Some(text)
            }
            ExportKind::Visible => Some(
                view.snapshot
                    .rows
                    .iter()
                    .map(|row| row.text.trim_end())
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            ExportKind::Retained => {
                capture = Some(view.session.export_retained_text());
                None
            }
            ExportKind::RetainedAnsi => {
                capture = Some(view.session.export_retained_ansi());
                None
            }
            ExportKind::Profile => match export_profile_json(&tab.profile) {
                Ok(content) => Some(content),
                Err(error) => {
                    self.status_message =
                        tr("Could not save: {error}").replace("{error}", &error.to_string());
                    cx.notify();
                    return;
                }
            },
        };
        self.save_in_progress = true;
        let save_epoch = self.save_epoch.clone();
        let generation = save_epoch
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            .wrapping_add(1);
        let background_epoch = save_epoch.clone();
        let directory = dirs::home_dir()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(std::env::temp_dir);
        let suggested = match kind {
            ExportKind::Selection => "metroterm-selection.txt",
            ExportKind::Visible => "metroterm-visible.txt",
            ExportKind::Retained => "metroterm-retained.txt",
            ExportKind::RetainedAnsi => "metroterm-retained.ansi",
            ExportKind::Profile => "metroterm-session.json",
        };
        let picker = cx.prompt_for_new_path(&directory, Some(suggested));
        cx.spawn(async move |weak, cx| {
            let selection = match picker.await {
                Ok(Ok(path)) => Ok(path),
                Ok(Err(_)) => {
                    #[cfg(target_os = "linux")]
                    {
                        cx.background_executor()
                            .spawn(async { choose_save_with_zenity() })
                            .await
                    }
                    #[cfg(not(target_os = "linux"))]
                    {
                        Err("Could not open the system file picker".to_owned())
                    }
                }
                Err(_) => Err("The file picker closed unexpectedly".to_owned()),
            };
            let captured = match (content, capture) {
                (Some(content), _) => Ok(content),
                (None, Some(receiver)) => receiver
                    .recv()
                    .await
                    .unwrap_or_else(|_| Err("Terminal capture failed.".to_owned())),
                (None, None) => Err("Terminal capture failed.".to_owned()),
            };
            let outcome = match (selection, captured) {
                (Ok(None), _) => ExportOutcome::Cancelled,
                (Err(error), _) | (Ok(Some(_)), Err(error)) => ExportOutcome::Error(error),
                (Ok(Some(path)), Ok(content)) => {
                    cx.background_executor()
                        .spawn(async move {
                            if background_epoch.load(std::sync::atomic::Ordering::Acquire)
                                != generation
                            {
                                return ExportOutcome::Cancelled;
                            }
                            match write_export_no_overwrite(&path, content.as_bytes()) {
                                Ok(()) => ExportOutcome::Saved(path, kind),
                                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                                    match inspect_export_target(&path) {
                                        Ok(expected) => ExportOutcome::Confirm(PendingExport {
                                            path,
                                            content,
                                            kind,
                                            expected,
                                        }),
                                        Err(err) => ExportOutcome::Error(err.to_string()),
                                    }
                                }
                                Err(err) => ExportOutcome::Error(err.to_string()),
                            }
                        })
                        .await
                }
            };
            let _ = parent_window.update(cx, |this, window, cx| {
                if save_epoch.load(std::sync::atomic::Ordering::Acquire) != generation {
                    return;
                }
                match outcome {
                    ExportOutcome::Confirm(pending)
                        if this.window_dialog.is_none()
                            && this.layout.active_modal.is_none()
                            && this.lock_view.is_none() =>
                    {
                        this.pending_export = Some(pending);
                        this.ask_window_dialog(WindowDialog::ReplaceExport, window, cx);
                    }
                    ExportOutcome::Confirm(_) => {
                        this.save_in_progress = false;
                        this.status_message =
                            tr("Save cancelled because another dialog is open.").to_owned();
                    }
                    ExportOutcome::Cancelled => {
                        this.save_in_progress = false;
                        this.status_message = tr("Save cancelled.").to_owned();
                    }
                    ExportOutcome::Saved(path, selected) => {
                        this.save_in_progress = false;
                        this.status_message = export_result_message(Ok((path, selected)));
                    }
                    ExportOutcome::Error(error) => {
                        this.save_in_progress = false;
                        this.status_message =
                            tr("Could not save: {error}").replace("{error}", tr(&error));
                    }
                }
                cx.notify();
            });
            let _ = weak;
        })
        .detach();
    }
}

pub(in crate::shell) fn export_profile_json(
    profile: &ConnectionProfile,
) -> serde_json::Result<String> {
    // Explicit fields prevent future credential fields from being silently exported.
    let proxy = match &profile.proxy {
        ProxySpec::None => serde_json::json!({"kind": "none"}),
        ProxySpec::Socks5 { host, port } => {
            serde_json::json!({"kind": "socks5", "host": host, "port": port})
        }
        ProxySpec::HttpConnect { host, port } => {
            serde_json::json!({"kind": "httpconnect", "host": host, "port": port})
        }
    };
    let value = serde_json::json!({
        "format": "metroterm-session", "version": 1,
        "profile": {
            "id": profile.id, "name": profile.name, "folder_id": profile.folder_id,
            "transport": profile.transport, "host": profile.host, "port": profile.port,
            "username": profile.username, "shell": profile.shell, "initial_cwd": profile.initial_cwd,
            "proxy": proxy, "proxy_username": profile.proxy_username, "proxy_remember_password": profile.proxy_remember_password, "proxy_credential_id": profile.proxy_credential_id, "use_global_proxy": profile.use_global_proxy, "favorite": profile.favorite, "local_echo": profile.local_echo, "sftp_enabled": profile.sftp_enabled, "ssh_auth": profile.ssh_auth, "ssh_identity_file": profile.ssh_identity_file, "ssh_remember_password": profile.ssh_remember_password, "ssh_jumps": profile.ssh_jumps, "serial": profile.serial,
        }
    });
    serde_json::to_string_pretty(&value).map(|s| format!("{s}\n"))
}

pub(in crate::shell) fn export_result_message(
    result: std::io::Result<(std::path::PathBuf, ExportKind)>,
) -> String {
    match result {
        Ok((path, kind)) => tr(match kind {
            ExportKind::Visible => "Saved visible terminal text to {path}",
            ExportKind::Selection => "Saved selected text to {path}",
            ExportKind::Retained => "Saved retained terminal text to {path}",
            ExportKind::RetainedAnsi => "Saved retained ANSI output to {path}",
            ExportKind::Profile => "Saved session configuration to {path}",
        })
        .replace("{path}", &path.to_string_lossy()),
        Err(error) => tr("Could not save: {error}").replace("{error}", tr(&error.to_string())),
    }
}

pub(in crate::shell) fn export_fingerprint(
    metadata: &std::fs::Metadata,
) -> std::io::Result<ExportFingerprint> {
    if !metadata.file_type().is_file() {
        return Err(std::io::Error::other(
            "Only regular files can be replaced; choose a different path.",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(std::io::Error::other(
                "Files with multiple hard links cannot be replaced.",
            ));
        }
        Ok(ExportFingerprint {
            length: metadata.len(),
            modified: metadata.modified().ok(),
            readonly: metadata.permissions().readonly(),
            device: metadata.dev(),
            inode: metadata.ino(),
            ctime: (metadata.ctime(), metadata.ctime_nsec()),
        })
    }
    #[cfg(not(unix))]
    {
        Ok(ExportFingerprint {
            length: metadata.len(),
            modified: metadata.modified().ok(),
            readonly: metadata.permissions().readonly(),
        })
    }
}

pub(in crate::shell) fn inspect_export_target(
    path: &std::path::Path,
) -> std::io::Result<ExportFingerprint> {
    export_fingerprint(&std::fs::symlink_metadata(path)?)
}

// The exact regular file selected before confirmation must still be present.
// Staging in the same directory avoids truncating it on write/permission errors.
pub(in crate::shell) fn replace_export(
    path: &std::path::Path,
    content: &[u8],
    expected: &ExportFingerprint,
) -> std::io::Result<()> {
    use std::io::Write;
    let changed = || std::io::Error::other("The destination changed; choose the file again.");
    if &inspect_export_target(path)? != expected {
        return Err(changed());
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if &export_fingerprint(&metadata)? != expected {
        return Err(changed());
    }
    let directory = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(content)?;
    temporary.flush()?;
    temporary
        .as_file()
        .set_permissions(metadata.permissions())?;
    if &inspect_export_target(path)? != expected {
        return Err(changed());
    }
    temporary.persist(path).map_err(|err| err.error)?;
    Ok(())
}

// Write a private temporary file in the destination directory and publish only
// if the chosen path does not exist. Existing files and symlinks are never replaced.
pub(in crate::shell) fn write_export_no_overwrite(
    path: &std::path::Path,
    content: &[u8],
) -> std::io::Result<()> {
    use std::io::Write;
    let directory = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(content)?;
    temporary.flush()?;
    temporary.persist_noclobber(path).map_err(|err| err.error)?;
    Ok(())
}

#[cfg(target_os = "linux")]
pub(in crate::shell) fn choose_save_with_zenity() -> Result<Option<std::path::PathBuf>, String> {
    let output = std::process::Command::new("zenity")
        .args(["--file-selection", "--save"])
        .output()
        .map_err(|_| "Could not open the system file picker".to_owned())?;
    if output.status.success() {
        let value = String::from_utf8(output.stdout)
            .map_err(|_| "The selected path is not valid UTF-8".to_owned())?;
        let value = value.trim_end_matches(['\r', '\n']);
        if value.is_empty() {
            Err("The file picker returned no path".to_owned())
        } else {
            Ok(Some(std::path::PathBuf::from(value)))
        }
    } else if output.status.code() == Some(1) {
        Ok(None)
    } else {
        Err("Could not open the system file picker".to_owned())
    }
}

#[cfg(target_os = "linux")]
pub(in crate::shell) fn choose_upload_with_zenity()
-> Result<Option<Vec<std::path::PathBuf>>, String> {
    let output = std::process::Command::new("zenity")
        .arg("--file-selection")
        .output()
        .map_err(|_| "Could not open the system file picker".to_owned())?;
    if output.status.success() {
        let value = String::from_utf8(output.stdout)
            .map_err(|_| "The selected path is not valid UTF-8".to_owned())?;
        let value = value.trim_end_matches(['\r', '\n']);
        if value.is_empty() {
            Err("The file picker returned no path".to_owned())
        } else {
            Ok(Some(vec![std::path::PathBuf::from(value)]))
        }
    } else if output.status.code() == Some(1) {
        Ok(None)
    } else {
        Err("Could not open the system file picker".to_owned())
    }
}
