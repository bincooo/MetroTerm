//! Opt-in MCP lifecycle for the workbench; write operations require approval.
use super::*;
use crate::shell::mcp_write::McpWriteApproval;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use term_mcp::{McpConfig, bridge::UiBridge, runtime::McpRuntime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Phase {
    Off,
    Starting,
    Running,
}

/// Drops the potentially blocking runtime on a background thread instead of the GPUI thread.
struct BackgroundRuntime(Option<McpRuntime>);
impl Drop for BackgroundRuntime {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            // If OS thread creation fails, the closure is dropped here, which still stops the
            // runtime synchronously rather than silently leaving the listener active.
            let _ = std::thread::Builder::new()
                .name("metroterm-mcp-stop".into())
                .spawn(move || drop(runtime));
        }
    }
}

pub(in crate::shell) struct McpControl {
    epoch: Arc<AtomicU64>,
    pub(in crate::shell) read_epoch: Arc<AtomicU64>,
    pub phase: Phase,
    /// Persisted opt-in configuration, stored in a private file.
    pub config: McpConfig,
    pub token: Zeroizing<String>,
    pub port: u16,
    pub error: Option<String>,
    /// Opt-in write capability for the next service start. Never persisted; defaults to off.
    pub allow_write: bool,
    /// At most one pending write approval; a new request while one is pending is rejected.
    pub pending_write: Option<McpWriteApproval>,
    runtime: Option<BackgroundRuntime>,
}
impl Default for McpControl {
    fn default() -> Self {
        Self {
            epoch: Arc::new(AtomicU64::new(0)),
            read_epoch: Arc::new(AtomicU64::new(0)),
            phase: Phase::Off,
            config: McpConfig::default(),
            token: Zeroizing::new(String::new()),
            port: term_mcp::DEFAULT_PORT,
            error: None,
            allow_write: false,
            pending_write: None,
            runtime: None,
        }
    }
}
impl McpControl {
    pub(in crate::shell) fn revoke_pending_reads(&self) {
        self.read_epoch.fetch_add(1, Ordering::AcqRel);
    }
    pub(in crate::shell) fn poll_liveness(&mut self) -> bool {
        if self.phase == Phase::Running
            && self
                .runtime
                .as_ref()
                .is_none_or(|runtime| runtime.0.as_ref().is_none_or(|worker| !worker.is_running()))
        {
            self.stop();
            self.error = Some("MCP service stopped unexpectedly".into());
            return true;
        }
        false
    }
    fn stop(&mut self) {
        // Revoke UI reads and any pending write approval synchronously, including during a
        // pending server startup. Dropping the approval drops its request, which closes the
        // reply channel and fails the network request.
        self.epoch.fetch_add(1, Ordering::AcqRel);
        self.revoke_pending_reads();
        self.pending_write = None;
        self.runtime = None;
        self.token.zeroize();
        self.phase = Phase::Off;
    }
}
impl Drop for McpControl {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(in crate::shell) fn same_config(a: &McpConfig, b: &McpConfig) -> bool {
    a.enabled == b.enabled
        && a.port == b.port
        && a.token == b.token
        && a.allow_write == b.allow_write
}
fn config_path() -> Result<std::path::PathBuf, String> {
    let home = std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .ok_or("HOME is unavailable")?;
    Ok(std::path::PathBuf::from(home).join(".metroterm/mcp.json"))
}
pub(in crate::shell) fn load_config() -> Result<McpConfig, String> {
    // The `settings.json` `mcp` section wins; `mcp.json` remains the fallback
    // until the first successful save migrates it away.
    match Workbench::read_settings_file()? {
        Some(settings) if settings.mcp.is_some() => Ok(settings.mcp.unwrap()),
        _ => load_config_at(&config_path()?),
    }
}
fn load_config_at(path: &std::path::Path) -> Result<McpConfig, String> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(McpConfig::default()),
        Err(e) => return Err(format!("Cannot read MCP configuration: {e}")),
    };
    let meta = file
        .metadata()
        .map_err(|e| format!("Cannot inspect MCP configuration: {e}"))?;
    if !meta.is_file() {
        return Err("MCP configuration is not a regular file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: `geteuid` 无参数、只读，返回当前进程有效用户 ID，不涉及指针或内存访问。
        if meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
            return Err("MCP configuration must be private and owned by the current user".into());
        }
    }
    #[cfg(not(unix))]
    {
        return Err("Persistent MCP credentials are not supported on this platform".into());
    }
    let mut data = Vec::new();
    file.take(8193)
        .read_to_end(&mut data)
        .map_err(|e| format!("Cannot read MCP configuration: {e}"))?;
    if data.len() > 8192 {
        return Err("MCP configuration is too large".into());
    }
    let config: McpConfig =
        serde_json::from_slice(&data).map_err(|_| "Invalid MCP configuration".to_owned())?;
    config.validate().map_err(str::to_owned)?;
    Ok(config)
}
pub(in crate::shell) fn save_config(config: &McpConfig) -> Result<(), String> {
    config.validate().map_err(str::to_owned)?;
    // Migrate into settings.json's `mcp` section, then drop the standalone file.
    Workbench::update_settings_file(|saved| saved.mcp = Some(config.clone()))?;
    if let Some(dir) = Workbench::config_dir() {
        let _ = std::fs::remove_file(dir.join("mcp.json"));
    }
    Ok(())
}
#[cfg_attr(not(test), allow(dead_code))]
fn save_config_at(path: &std::path::Path, config: &McpConfig) -> Result<(), String> {
    config.validate().map_err(str::to_owned)?;
    let dir = path.parent().ok_or("Invalid MCP configuration path")?;
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("Cannot create MCP configuration directory: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
        let temp = dir.join(format!(".mcp.{}.tmp", std::process::id()));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .mode(0o600)
            .open(&temp)
            .map_err(|e| e.to_string())?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|e| e.to_string())?;
        serde_json::to_writer(&mut file, config).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        std::fs::rename(temp, path).map_err(|e| e.to_string())?;
    }
    #[cfg(not(unix))]
    {
        // Refuse to persist bearer credentials until a private ACL implementation exists.
        return Err("Persisting MCP credentials is not supported on this platform".into());
    }
    Ok(())
}

impl Workbench {
    /// Explicitly start an ephemeral-token service. Persistent preferences use the
    /// separately validated configuration path and remain disabled by default.
    #[allow(dead_code)]
    pub(in crate::shell) fn start_desktop_mcp(
        &mut self,
        port: u16,
        allow_write: bool,
        cx: &mut Context<Self>,
    ) {
        let token = match McpConfig::generate_token() {
            Ok(token) => token,
            Err(error) => {
                self.mcp.error = Some(error.to_owned());
                cx.notify();
                return;
            }
        };
        self.start_desktop_mcp_config(
            McpConfig {
                enabled: true,
                port,
                token,
                allow_write,
            },
            cx,
        );
    }
    pub(in crate::shell) fn start_desktop_mcp_config(
        &mut self,
        config: McpConfig,
        cx: &mut Context<Self>,
    ) {
        if self.mcp.phase != Phase::Off
            || self.lock_state.lock_view.is_some()
            || self.lock_state.lock_broken
            || !config.enabled
        {
            return;
        }
        let port = config.port;
        let allow_write = config.allow_write;
        let token = config.token.clone();
        self.mcp.allow_write = allow_write;
        if let Err(error) = config.validate() {
            self.mcp.error = Some(error.to_owned());
            cx.notify();
            return;
        }
        let generation = self
            .mcp
            .epoch
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        self.mcp.phase = Phase::Starting;
        self.mcp.error = None;
        self.mcp.port = port;
        self.mcp.token = Zeroizing::new(token);
        let (bridge, receiver) = UiBridge::new();
        Self::mcp_attach_guarded_bridge(receiver, self.mcp.epoch.clone(), generation, cx);
        let epoch = self.mcp.epoch.clone();
        cx.spawn(async move |weak: gpui::WeakEntity<Self>, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    // A previous listener is stopped asynchronously. On reconfiguration its
                    // port may remain occupied briefly; retry only that transient bind error.
                    for attempt in 0..20 {
                        if epoch.load(Ordering::Acquire) != generation {
                            return Err("MCP startup cancelled".to_owned());
                        }
                        match McpRuntime::start(config.clone(), bridge.clone()) {
                            Ok(runtime) => return Ok(BackgroundRuntime(Some(runtime))),
                            Err(error)
                                if error.contains("Address already in use") && attempt < 19 =>
                            {
                                std::thread::sleep(Duration::from_millis(100));
                            }
                            Err(error) => return Err(error),
                        }
                    }
                    Err("MCP startup failed".to_owned())
                })
                .await;
            let _ = weak.update(cx, |wb, cx| {
                if wb.mcp.epoch.load(Ordering::Acquire) != generation
                    || wb.mcp.phase != Phase::Starting
                {
                    return;
                }
                match result {
                    Ok(runtime) => {
                        wb.mcp.runtime = Some(runtime);
                        wb.mcp.phase = Phase::Running;
                    }
                    Err(error) => {
                        wb.mcp.stop();
                        wb.mcp.error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(in crate::shell) fn stop_read_only_mcp(&mut self, cx: &mut Context<Self>) {
        self.mcp.stop();
        self.mcp.error = None;
        cx.notify();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        sync::mpsc,
    };

    #[test]
    fn persistent_mcp_config_is_private_and_rejects_unsafe_files() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        let original = McpConfig {
            enabled: true,
            port: 18731,
            token: McpConfig::generate_token().unwrap(),
            allow_write: true,
        };
        save_config_at(&path, &original).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let restored = load_config_at(&path).unwrap();
        assert!(same_config(&original, &restored));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load_config_at(&path).is_err());
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink("/dev/null", &path).unwrap();
        assert!(load_config_at(&path).is_err());
    }

    #[test]
    #[ignore = "requires isolated X11 and default MCP port"]
    fn settings_actions_start_copy_and_stop_without_persisting_token() {
        let probe = std::net::TcpListener::bind(("127.0.0.1", term_mcp::DEFAULT_PORT))
            .expect("MCP test port busy");
        drop(probe);
        let result = super::super::gui_tests::run_gui_phases(
            120,
            Duration::from_millis(100),
            |_| {},
            WindowOptions {
                show: true,
                ..Default::default()
            },
            |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, false, cx)),
            (0u32, String::new()),
            "timed out".to_owned(),
            Some(Box::new(|(phase, _)| *phase)),
            move |(phase, expected), app, handle| {
                if *phase == 0 {
                    let _ = handle.update(app, |wb, _, cx| {
                        wb.open_modal_window(ActiveModal::Settings, cx)
                    });
                    *phase = 1;
                    return Ok(false);
                }
                let dialog = match handle.update(app, |wb, _, _| {
                    wb.dialog_state.dialog_window.as_ref().map(|(_, h)| *h)
                }) {
                    Ok(Some(h)) => h,
                    _ => return Ok(false),
                };
                if *phase == 1 {
                    let _ = dialog.update(app, |dialog, _, cx| dialog.start_mcp_from_settings(cx));
                    *phase = 2;
                }
                if *phase == 2 {
                    let state = handle.update(app, |wb, _, _| {
                        (wb.mcp.phase, wb.mcp.token.to_string(), wb.mcp.error.clone())
                    });
                    match state {
                        Ok((Phase::Running, token, _)) => {
                            *expected = token;
                            *phase = 3;
                        }
                        Ok((Phase::Off, _, Some(error))) => return Err(error),
                        _ => {}
                    }
                }
                if *phase == 3 {
                    let _ =
                        dialog.update(app, |dialog, _, cx| dialog.copy_mcp_token_from_settings(cx));
                    let copied = app.update(|cx| cx.read_from_clipboard().and_then(|v| v.text()));
                    if copied.as_deref() != Some(expected.as_str()) {
                        return Err("clipboard token mismatch".into());
                    }
                    let _ = handle.update(app, |wb, _, _| {
                        wb.lock_state.lock_view = Some(LockView::Locked)
                    });
                    app.update(|cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                            "clipboard-sentinel".into(),
                        ))
                    });
                    let _ =
                        dialog.update(app, |dialog, _, cx| dialog.copy_mcp_token_from_settings(cx));
                    let locked_copy =
                        app.update(|cx| cx.read_from_clipboard().and_then(|v| v.text()));
                    if locked_copy.as_deref() != Some("clipboard-sentinel") {
                        return Err("token copied while locked".into());
                    }
                    let _ = handle.update(app, |wb, _, _| wb.lock_state.lock_view = None);
                    let _ = dialog.update(app, |dialog, _, cx| dialog.stop_mcp_from_settings(cx));
                    let stopped = handle.update(app, |wb, _, cx| {
                        wb.persist_workspaces(cx);
                        let saved = Workbench::settings_path()
                            .and_then(|p| std::fs::read_to_string(p).ok())
                            .unwrap_or_default();
                        wb.mcp.phase == Phase::Off
                            && wb.mcp.token.is_empty()
                            && !saved.contains(&*expected)
                    });
                    if !matches!(stopped, Ok(true)) {
                        return Err("stop or token persistence check failed".into());
                    }
                    return Ok(true);
                }
                Ok(false)
            },
            None,
        );
        result.expect("MCP settings actions");
    }

    #[test]
    #[ignore = "requires isolated X11 and a real local PTY"]
    fn controlled_start_stop_and_failed_bind_keep_default_off() {
        let reserved = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = reserved.local_addr().unwrap().port();
        drop(reserved);
        struct State {
            phase: u32,
            held: Option<std::net::TcpListener>,
            deadline: Instant,
            tx: mpsc::Sender<Result<String, String>>,
            rx: mpsc::Receiver<Result<String, String>>,
        }
        let (tx, rx) = mpsc::channel();
        let result = super::super::gui_tests::run_gui_phases(
            250,
            Duration::from_millis(100),
            |_| {},
            WindowOptions {
                show: true,
                ..Default::default()
            },
            |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
            State {
                phase: 0,
                held: None,
                deadline: Instant::now(),
                tx,
                rx,
            },
            "timed out".to_owned(),
            Some(Box::new(|state| state.phase)),
            move |state, app, handle| {
                super::super::gui_tests::update_workbench(
                    handle,
                    app,
                    |wb, _, cx| -> Result<bool, String> {
                        match state.phase {
                            0 => {
                                if wb.mcp.phase != Phase::Off || !wb.mcp.token.is_empty() {
                                    return Err("not disabled by default".into());
                                }
                                wb.lock_state.lock_view = Some(LockView::Locked);
                                wb.start_desktop_mcp(port, false, cx);
                                if wb.mcp.phase != Phase::Off {
                                    return Err("started while locked".into());
                                }
                                wb.lock_state.lock_view = None;
                                wb.start_desktop_mcp(port, false, cx);
                                state.phase = 1;
                            }
                            1 if wb.mcp.phase == Phase::Running => {
                                let token = wb.mcp.token.to_string();
                                if token.len() != 64 {
                                    return Err("bad generated token".into());
                                }
                                let tx = state.tx.clone();
                                std::thread::spawn(move || {
                                    let r = (|| -> Result<String, String> {
                                        let mut c =
                                            std::net::TcpStream::connect(("127.0.0.1", port))
                                                .map_err(|e| e.to_string())?;
                                        c.set_read_timeout(Some(Duration::from_secs(3)))
                                            .map_err(|e| e.to_string())?;
                                        let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_terminals","arguments":{}}}"#;
                                        write!(c, "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).map_err(|e| e.to_string())?;
                                        let mut response = String::new();
                                        c.read_to_string(&mut response)
                                            .map_err(|e| e.to_string())?;
                                        Ok(response)
                                    })();
                                    let _ = tx.send(r);
                                });
                                state.phase = 2;
                            }
                            1 if wb.mcp.phase == Phase::Off => {
                                return Err(format!("start failed: {:?}", wb.mcp.error));
                            }
                            2 => {
                                if let Ok(response) = state.rx.try_recv() {
                                    let response = response?;
                                    if !response.contains("200 OK")
                                        || !response.contains("terminals")
                                    {
                                        return Err("read-only request failed".into());
                                    }
                                    wb.stop_read_only_mcp(cx);
                                    if wb.mcp.phase != Phase::Off || !wb.mcp.token.is_empty() {
                                        return Err("stop did not revoke state".into());
                                    }
                                    // Settings may immediately replace the token or write policy on the same port.
                                    wb.start_desktop_mcp(port, false, cx);
                                    state.phase = 21;
                                }
                            }
                            21 if wb.mcp.phase == Phase::Running => {
                                wb.stop_read_only_mcp(cx);
                                state.deadline = Instant::now() + Duration::from_secs(5);
                                state.phase = 3;
                            }
                            21 if wb.mcp.phase == Phase::Off => {
                                return Err(format!(
                                    "immediate same-port restart failed: {:?}",
                                    wb.mcp.error
                                ));
                            }
                            3 => match std::net::TcpListener::bind(("127.0.0.1", port)) {
                                Ok(listener) => {
                                    state.held = Some(listener);
                                    wb.start_desktop_mcp(port, false, cx);
                                    state.phase = 4;
                                }
                                Err(_) if Instant::now() < state.deadline => {}
                                Err(e) => return Err(format!("listener not released: {e}")),
                            },
                            4 if wb.mcp.phase == Phase::Off => {
                                if wb.mcp.error.is_none() || !wb.mcp.token.is_empty() {
                                    return Err("bind error not surfaced or token retained".into());
                                }
                                drop(state.held.take());
                                wb.start_desktop_mcp(port, false, cx);
                                wb.stop_read_only_mcp(cx); // cancel while starting, before the worker can commit
                                if wb.mcp.phase != Phase::Off || !wb.mcp.token.is_empty() {
                                    return Err("starting cancellation failed".into());
                                }
                                state.phase = 5;
                                state.deadline = Instant::now() + Duration::from_millis(1000);
                            }
                            5 if Instant::now() >= state.deadline => {
                                if wb.mcp.phase != Phase::Off {
                                    return Err("stale start re-enabled MCP".into());
                                }
                                for tab in &wb.tabs {
                                    tab.primary_view.read(cx).session.shutdown();
                                }
                                return Ok(true);
                            }
                            _ => {}
                        }
                        Ok(false)
                    },
                )
            },
            None,
        );
        result.expect("MCP controller lifecycle");
    }
}
