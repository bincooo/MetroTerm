//! 配置路径、读写与工作区持久化。

use super::*;

impl Workbench {
    pub(in crate::shell) fn config_dir() -> Option<std::path::PathBuf> {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|home| std::path::PathBuf::from(home).join(".metroterm"))
    }

    pub(in crate::shell) fn lock_path() -> Result<std::path::PathBuf, String> {
        Ok(Self::config_dir()
            .ok_or("找不到 HOME 目录")?
            .join("lock.json"))
    }

    pub(super) fn load_legacy_lock() -> Result<term_lock::LockSettings, String> {
        Self::lock_path()
            .and_then(|path| term_lock::LockSettings::load(&path).map_err(|e| e.to_string()))
    }

    /// The standalone `lock.json` is migrated into `settings.json`'s `lock` section.
    pub(in crate::shell) fn save_lock_settings(
        settings: &term_lock::LockSettings,
    ) -> Result<(), String> {
        Self::update_settings_file(|saved| saved.lock = Some(settings.clone()))?;
        if let Some(dir) = Self::config_dir() {
            let _ = std::fs::remove_file(dir.join("lock.json"));
        }
        Ok(())
    }

    /// Persist the `log` section of `settings.json` (replacing `log-settings.json`).
    pub(in crate::shell) fn persist_log_settings(settings: &LogSettings) -> Result<(), String> {
        Self::update_settings_file(|saved| saved.log = Some(settings.clone()))?;
        if let Some(dir) = Self::config_dir() {
            let _ = std::fs::remove_file(dir.join("log-settings.json"));
        }
        Ok(())
    }

    /// Session-side persistence (`sessions.json`).
    pub(in crate::shell) fn persistence_path() -> Option<std::path::PathBuf> {
        Self::config_dir().map(|dir| dir.join("sessions.json"))
    }

    /// Settings-side persistence (`settings.json`, incl. lock/mcp/log sections).
    pub(in crate::shell) fn settings_path() -> Option<std::path::PathBuf> {
        Self::config_dir().map(|dir| dir.join("settings.json"))
    }

    /// Pre-split combined file: read as a fallback until the first successful save.
    pub(in crate::shell) fn legacy_persistence_path() -> Option<std::path::PathBuf> {
        Self::config_dir().map(|dir| dir.join("workspaces.json"))
    }

    /// Read `settings.json`. `Ok(None)` when neither it nor the legacy combined
    /// file exists; `Err` when `settings.json` exists but cannot be parsed.
    pub(in crate::shell) fn read_settings_file() -> Result<Option<SavedSettings>, String> {
        let Some(path) = Self::settings_path() else {
            return Ok(None);
        };
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<SavedSettings>(&bytes)
                .map(Some)
                .map_err(|e| format!("settings.json 无效: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Seed from the legacy combined file so a lock/mcp/log save before
                // the first full persist cannot reset the other preferences.
                let Some(legacy) = Self::legacy_persistence_path() else {
                    return Ok(None);
                };
                match std::fs::read(&legacy) {
                    Ok(bytes) => Ok(serde_json::from_slice::<SavedWorkspaces>(&bytes)
                        .ok()
                        .map(|saved| SavedSettings::from(&saved))),
                    Err(_) => Ok(None),
                }
            }
            Err(e) => Err(format!("读取设置失败: {e}")),
        }
    }

    /// Read-modify-write of `settings.json` (atomic, private).
    pub(in crate::shell) fn update_settings_file(
        update: impl FnOnce(&mut SavedSettings),
    ) -> Result<(), String> {
        let path = Self::settings_path().ok_or("找不到 HOME 目录")?;
        let mut settings = match Self::read_settings_file()? {
            Some(settings) => settings,
            None => serde_json::from_value(serde_json::json!({}))
                .expect("empty settings with all-default fields"),
        };
        update(&mut settings);
        let bytes = serde_json::to_vec_pretty(&settings).map_err(|e| e.to_string())?;
        Self::write_private_json(&path, &bytes).map_err(|e| e.to_string())
    }

    /// Atomically replace `path` with `bytes` (0600 file, 0700 directory).
    pub(in crate::shell) fn write_private_json(
        path: &std::path::Path,
        bytes: &[u8],
    ) -> std::io::Result<()> {
        let dir = path
            .parent()
            .ok_or_else(|| std::io::Error::other("invalid config path"))?;
        std::fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "config".into());
            let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            use std::io::Write as _;
            file.write_all(bytes)?;
            file.sync_all()?;
            std::fs::rename(&tmp, path)?;
        }
        #[cfg(not(unix))]
        {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "config".into());
            let tmp = dir.join(format!(".{name}.tmp"));
            std::fs::write(&tmp, bytes)?;
            std::fs::rename(&tmp, path)?;
        }
        Ok(())
    }

    /// Remove the pre-split configuration files after a successful save.
    pub(super) fn remove_legacy_configs(dir: &std::path::Path) {
        for name in [
            "workspaces.json",
            "lock.json",
            "mcp.json",
            "log-settings.json",
        ] {
            let _ = std::fs::remove_file(dir.join(name));
        }
    }

    /// Read a valid saved size before the main OS window is created.
    pub fn saved_main_window_size() -> Option<(f32, f32)> {
        let path = Self::persistence_path()?;
        let data = match std::fs::read(path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::read(Self::legacy_persistence_path()?).ok()?
            }
            Err(_) => return None,
        };
        let saved: SavedWorkspaces = serde_json::from_slice(&data).ok()?;
        if saved.version != 1
            || saved.windows.is_empty()
            || saved.windows.len() > 32
            || saved.current_window >= saved.windows.len()
            || saved.windows.iter().any(|w| w.tabs.len() > 64)
        {
            return None;
        }
        let size = saved.main_window_size.filter(|s| s.valid())?;
        Some((size.width, size.height))
    }

    /// Ignore fullscreen/maximized dimensions so the previous normal size survives.
    pub(in crate::shell) fn capture_main_window_size(&mut self, window: &Window) {
        if window.is_maximized() || window.is_fullscreen() {
            return;
        }
        if let WindowBounds::Windowed(bounds) = window.window_bounds() {
            let size = SavedWindowSize {
                width: f32::from(bounds.size.width),
                height: f32::from(bounds.size.height),
            };
            if size.valid() {
                self.main_window_size = Some(size);
            }
        }
    }

    pub(in crate::shell) fn saved_workspace(
        name: &str,
        layout: &WorkbenchLayoutState,
        dock_panes: &DockWorkspacePanes,
        tabs: &[TerminalTabEntry],
        active_tab_idx: usize,
        filer_state: &PanelState,
        split: (&Option<TerminalSplit>, bool),
    ) -> SavedWorkspace {
        let mut layout = layout.clone();
        let mut panel_persisted = serde_json::Map::new();
        PanelState::merge_fragment(
            &mut panel_persisted,
            filer_state,
            term_panel_api::PANEL_STATE_PERSISTED,
        );
        // Modal/lock state is transient and must never strand the restored UI.
        layout.active_modal = None;
        layout.locked = false;
        layout.focus_mode = false;
        SavedWorkspace {
            name: name.to_owned(),
            layout,
            dock_panes: dock_panes.clone(),
            tabs: tabs
                .iter()
                .map(|tab| SavedTab {
                    id: tab.id.clone(),
                    title: tab.title.clone(),
                    default_title: Some(tab.default_title.clone()),
                    profile: tab.profile.clone(),
                })
                .collect(),
            active_tab_idx,
            panel_persisted,
            terminal_split: split.0.clone(),
            split_zoomed: split.1,
        }
    }

    pub fn persist_workspaces(&mut self, cx: &mut Context<Self>) {
        if self.persistence_blocked {
            self.status_message = "布局文件无效，已保留原文件且暂停保存".into();
            return;
        }
        let Some(request) = self.build_persist_request(cx) else {
            return;
        };
        // 只把快照投递到后台 worker；序列化与磁盘 I/O 不再占用 UI 线程。
        if let Ok(mut slot) = self.persistence_slot.lock() {
            *slot = Some(request);
        }
        let _ = self.persistence_wake.try_send(());
    }

    /// 退出路径专用：同步写入，确保进程退出前最后一次配置落盘。
    pub fn persist_workspaces_sync(&mut self, cx: &mut Context<Self>) {
        if self.persistence_blocked {
            self.status_message = "布局文件无效，已保留原文件且暂停保存".into();
            return;
        }
        let Some(request) = self.build_persist_request(cx) else {
            return;
        };
        let mut fingerprint = None;
        match request.execute(&mut fingerprint) {
            PersistStatus::Saved | PersistStatus::Unchanged => {}
            PersistStatus::SerializeFailed => {
                self.status_message =
                    i18n("Could not serialize configuration; settings were not saved.").to_owned();
            }
            PersistStatus::Failed(err) => {
                self.status_message = format!("保存布局失败: {err}");
                log::error!("saving workspaces: {err}");
            }
        }
    }

    /// 在 UI 线程构建持久化快照（仅 clone，不做序列化/IO）。
    fn build_persist_request(&self, cx: &App) -> Option<PersistRequest> {
        if self.persistence_blocked {
            return None;
        }
        let path = Self::persistence_path()?;
        let files_snapshot = self.files_panel.read(cx).snapshot();
        let windows = self
            .windows
            .iter()
            .enumerate()
            .map(|(i, w)| {
                if i == self.current_window {
                    let normal_layout = self
                        .focus_runtime
                        .as_ref()
                        .map(|r| r.restored_layout(&self.layout));
                    let normal_dock = self
                        .focus_runtime
                        .as_ref()
                        .map(|r| &r.dock)
                        .unwrap_or(&self.dock_panes);
                    Self::saved_workspace(
                        &w.name,
                        normal_layout.as_ref().unwrap_or(&self.layout),
                        normal_dock,
                        &self.tabs,
                        self.active_tab_idx,
                        &files_snapshot,
                        (&self.terminal_split, self.split_zoomed),
                    )
                } else {
                    let state = w.state.as_ref().expect("inactive workspace has state");
                    Self::saved_workspace(
                        &w.name,
                        &state.layout,
                        &state.dock_panes,
                        &state.tabs,
                        state.active_tab_idx,
                        &state.filer_state,
                        (&state.terminal_split, state.split_zoomed),
                    )
                }
            })
            .collect();
        let explorer_snapshot = self.explorer_panel.read(cx).snapshot();
        let explorer_settings = explorer_snapshot.fragment(term_panel_api::PANEL_STATE_SETTINGS);
        let explorer = explorer_settings
            .and_then(|settings| settings.get("explorer"))
            .cloned()
            .and_then(|value| serde_json::from_value::<ExplorerTree>(value).ok())
            .unwrap_or_else(ExplorerTree::default);
        let recent_profile_ids = explorer_settings
            .and_then(|settings| settings.get("recent_profile_ids"))
            .cloned()
            .and_then(|value| serde_json::from_value::<Vec<String>>(value).ok())
            .unwrap_or_default();
        let saved = SavedWorkspaces {
            version: 1,
            current_window: self.current_window,
            explorer,
            recent_profile_ids,
            windows,
            main_window_size: self.main_window_size,
            tunnels: self.tunnels_panel.read(cx).saved_configs(),
            settings: PersistedSettings {
                snippets: self.snippets.clone(),
                focus_options: self.focus_options.clone(),
                font_ligatures: self.font_ligatures,
                ui_font: self.ui_font.clone(),
                ui_font_size: self.ui_font_size,
                terminal_font: self.terminal_font.clone(),
                terminal_scheme_path: self.terminal_scheme_path.clone(),
                bold_text: self.bold_text,
                cursor_blink: self.cursor_blink,
                cursor_style: self.cursor_style,
                scrollback_lines: self.scrollback_lines,
                background_opacity: self.background_opacity,
                window_opacity: self.window_opacity,
                agent_sound: self.agent_sound,
                agent_sound_choice: self.agent_sound_choice,
                language: self.language,
                native_titlebar: self.native_titlebar,
                global_proxy: self.proxy_state.global_proxy.clone(),
                global_proxy_username: self.proxy_state.global_proxy_username.clone(),
                global_proxy_credential_id: self.proxy_state.global_proxy_credential_id.clone(),
                default_session: self.default_session.clone(),
                default_ssh_port: Some(self.default_ssh_port),
                default_shell: Some(self.default_shell.clone()),
            },
        };
        // Split the combined document into sessions.json + settings.json; the
        // settings file carries the migrated lock/mcp/log sections.
        let mut settings = SavedSettings::from(&saved);
        let sessions = SavedSessions::from(saved);
        settings.lock = Some(self.lock_state.lock_settings.clone());
        settings.mcp = Some(self.mcp.config.clone());
        settings.log = Some(self.logger.settings.clone());
        Some(PersistRequest {
            path,
            sessions,
            settings,
        })
    }
}
