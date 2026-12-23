//! 生命周期：构造、配置路径与持久化（`persist.rs`）、偏好应用与恢复、退出。

mod persist;

use super::*;

/// 一次待落盘的配置快照。所有字段均 `Send`，可在后台线程序列化与写盘。
pub(crate) struct PersistRequest {
    path: std::path::PathBuf,
    sessions: SavedSessions,
    settings: SavedSettings,
}

/// 后台持久化结果。仅用于日志/状态，UI 侧不依赖其回传。
pub(crate) enum PersistStatus {
    Saved,
    Unchanged,
    SerializeFailed,
    Failed(String),
}

impl PersistRequest {
    /// 序列化并原子写盘。`last_fingerprint` 用于跨次去重（内容未变则跳过写盘）。
    fn execute(&self, last_fingerprint: &mut Option<Vec<u8>>) -> PersistStatus {
        let Ok(session_bytes) = serde_json::to_vec_pretty(&self.sessions) else {
            return PersistStatus::SerializeFailed;
        };
        let Ok(settings_bytes) = serde_json::to_vec_pretty(&self.settings) else {
            return PersistStatus::SerializeFailed;
        };
        let mut fingerprint = session_bytes.clone();
        fingerprint.push(0x1e);
        fingerprint.extend_from_slice(&settings_bytes);
        if last_fingerprint.as_ref() == Some(&fingerprint) {
            return PersistStatus::Unchanged;
        }
        let Some(dir) = self.path.parent() else {
            return PersistStatus::Failed("invalid config path".into());
        };
        let settings_path = dir.join("settings.json");
        let result = (|| -> std::io::Result<()> {
            Workbench::write_private_json(&self.path, &session_bytes)?;
            Workbench::write_private_json(&settings_path, &settings_bytes)?;
            Workbench::remove_legacy_configs(dir);
            Ok(())
        })();
        match result {
            Ok(()) => {
                *last_fingerprint = Some(fingerprint);
                PersistStatus::Saved
            }
            Err(err) => PersistStatus::Failed(err.to_string()),
        }
    }
}

/// Cloned panel handles driven by the single 530ms caret tick. Adding an
/// input-bearing panel extends this list once instead of wiring a private timer.
struct PanelCaretTicks {
    explorer: Entity<term_explorer::Panel>,
    session: Entity<term_session::Panel>,
    sender: Entity<term_sender::Panel>,
    files: Entity<term_files::Panel>,
    monitor: Entity<term_monitor::Panel>,
}

impl PanelCaretTicks {
    fn tick(&self, views: &[Entity<term_terminal::TerminalView>], cx: &mut gpui::AsyncApp) {
        self.explorer.update(cx, |panel, pcx| panel.tick_caret(pcx));
        self.session.update(cx, |panel, pcx| panel.tick_caret(pcx));
        self.sender.update(cx, |panel, pcx| panel.tick_caret(pcx));
        self.files.update(cx, |panel, pcx| panel.tick_caret(pcx));
        self.monitor.update(cx, |panel, pcx| panel.tick_caret(pcx));
        for view in views {
            view.update(cx, |view, vcx| view.tick_caret(vcx));
        }
    }
}

/// 后台持久化 worker：等待唤醒，取走最新快照并落盘。
/// 以「槽位 + 信号」合并请求，短时间内的多次保存只写最后一版。
pub(crate) async fn run_persist_worker(
    slot: std::sync::Arc<std::sync::Mutex<Option<PersistRequest>>>,
    wake: async_channel::Receiver<()>,
) {
    let mut last_fingerprint: Option<Vec<u8>> = None;
    while wake.recv().await.is_ok() {
        loop {
            let request = slot.lock().ok().and_then(|mut s| s.take());
            let Some(request) = request else { break };
            match request.execute(&mut last_fingerprint) {
                PersistStatus::Saved => log::debug!("workspace configuration saved"),
                PersistStatus::Unchanged => {}
                PersistStatus::SerializeFailed => {
                    log::error!("could not serialize workspace configuration")
                }
                PersistStatus::Failed(err) => log::error!("saving workspaces: {err}"),
            }
        }
    }
}

impl Workbench {
    /// Register focus/blur and window-activation cleanup for every docked panel
    /// that owns a text input. New input-bearing panels extend this single
    /// entry point instead of every window setup site.
    pub fn observe_panel_focuses(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        panel_host::observe_field_focus(self.explorer_panel.clone(), window, cx, |panel| {
            panel.clear_stale_field()
        });
        panel_host::observe_field_focus(self.session_panel.clone(), window, cx, |panel| {
            panel.clear_stale_field()
        });
        panel_host::observe_field_focus(self.sender_panel.clone(), window, cx, |panel| {
            panel.clear_stale_field()
        });
        panel_host::observe_field_focus(self.files_panel.clone(), window, cx, |panel| {
            panel.clear_stale_field()
        });
        panel_host::observe_field_focus(self.monitor_panel.clone(), window, cx, |panel| {
            panel.clear_stale_field()
        });
    }

    /// Close native workbench popups if their parent moves, resizes or loses OS focus.
    pub fn observe_popup_parent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus_handle = self.focus_handle.clone();
        cx.on_blur(&focus_handle, window, |this, _window, cx| {
            if this.clear_stale_input_when_unowned(cx) {
                cx.notify();
            }
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            this.update_agent_viewed(window.is_window_active(), window.is_visible(), cx);
            if !window.is_window_active() {
                this.tmux_resize_repeat = None;
                // Whole-window deactivation hides the caret immediately; also
                // drop stale active-input flags unless a separate dialog owns them.
                if this.clear_stale_input_when_unowned(cx) {
                    cx.notify();
                }
            } else if this.dialog_state.dialog_window.is_some()
                || this.dialog_state.native_confirmation_open
            {
                this.activate_top_dialog(cx);
            }
            cx.notify();
            if !window.is_window_active() {
                dismiss_metro_tooltips(cx);
                if this.has_open_popover() || this.native_workbench_popup_open {
                    this.close_popovers();
                    cx.notify();
                }
            }
        })
        .detach();
        self.window_opacity_supported = opacity::is_supported(window);
        self.main_window_handle = window.window_handle().downcast::<Workbench>();
        self.capture_main_window_size(window);
        cx.observe_window_bounds(window, |this, window, cx| {
            this.capture_main_window_size(window);
            if this.native_workbench_popup_open {
                this.close_popovers();
                cx.notify();
            }
        })
        .detach();
    }

    pub fn new(
        initial_theme: MetroThemeMode,
        spawn_real_pty: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        register_bundled_terminal_fonts(cx);
        let mut layout = WorkbenchLayoutState {
            theme_mode: initial_theme,
            ..Default::default()
        };
        // Match MetroTerm's default frame (`layout.ts`): Right Panel starts hidden at the right edge;
        // drag its 3px right-edge handle left (or press Ctrl+Shift+M) to pull it out.
        layout.right_panel_visible = false;

        let theme = MetroTheme::for_mode(initial_theme);
        let files_host = Rc::new(files::FilesHostAdapter::new(cx.entity().downgrade()));
        let files_panel = cx.new(|pcx| term_files::Panel::new(files_host.clone(), pcx));
        let sender_host = Rc::new(sender::SenderHostAdapter::new(cx.entity().downgrade()));
        let sender_panel = cx.new(|pcx| term_sender::Panel::new(sender_host.clone(), pcx));
        let explorer_host = Rc::new(explorer::ExplorerHostAdapter::new(cx.entity().downgrade()));
        let explorer_panel = cx.new(|pcx| term_explorer::Panel::new(explorer_host.clone(), pcx));
        let session_host = Rc::new(session::SessionHostAdapter::new(cx.entity().downgrade()));
        let session_panel = cx.new(|pcx| term_session::Panel::new(session_host.clone(), pcx));
        let monitor_host = Rc::new(monitor::MonitorHostAdapter::new(cx.entity().downgrade()));
        let monitor_panel = cx.new(|pcx| term_monitor::Panel::new(monitor_host.clone(), pcx));
        let tunnels_host = Rc::new(tunnel::TunnelsHostAdapter::new(cx.entity().downgrade()));
        let tunnels_panel = cx.new(|pcx| term_tunnel::Panel::new(tunnels_host.clone(), pcx));
        let panel_registry = PanelRegistry::builtins(
            explorer_panel.clone(),
            files_panel.clone(),
            sender_panel.clone(),
            session_panel.clone(),
            monitor_panel.clone(),
            tunnels_panel.clone(),
        );

        // 后台持久化 worker：序列化与磁盘写入不再阻塞 UI 线程。
        let (persistence_slot, persistence_wake) = {
            let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
            let (wake, rx) = async_channel::unbounded();
            let worker_slot = slot.clone();
            cx.background_executor()
                .spawn(async move { run_persist_worker(worker_slot, rx).await })
                .detach();
            (slot, wake)
        };

        // Periodic timer (530ms): drives input caret blink, Filer `Follow terminal` CWD sync, and Host Monitor sampling.
        let files_tick = files_panel.clone();
        let monitor_tick = monitor_panel.clone();
        let tunnels_tick = tunnels_panel.clone();
        let caret_ticks = PanelCaretTicks {
            explorer: explorer_panel.clone(),
            session: session_panel.clone(),
            sender: sender_panel.clone(),
            files: files_panel.clone(),
            monitor: monitor_panel.clone(),
        };
        cx.spawn(async move |weak: gpui::WeakEntity<Self>, cx| {
            let mut last_session_states = Vec::new();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let mut find_caret_views = Vec::new();
                let alive = weak
                    .update(cx, |this, cx| {
                        this.persist_workspaces(cx);
                        let session_states: Vec<_> = this
                            .tabs
                            .iter()
                            .map(|tab| {
                                (
                                    tab.id.clone(),
                                    tab.primary_view.read(cx).session.runtime_state(),
                                    tab.primary_view.read(cx).session.agent_status(),
                                )
                            })
                            .collect();
                        let mut changed = session_states != last_session_states;
                        changed |= this.mcp_poll_liveness(cx);
                        last_session_states = session_states;
                        let alert = this.tabs.iter().fold(false, |alert, tab| {
                            tab.primary_view.read(cx).session.take_agent_alert() | alert
                        }) | this
                            .windows
                            .iter()
                            .filter_map(|workspace| workspace.state.as_ref())
                            .flat_map(|workspace| workspace.tabs.iter())
                            .fold(false, |alert, tab| {
                                tab.primary_view.read(cx).session.take_agent_alert() | alert
                            });
                        if alert {
                            let _ = crate::shell::agent::play(this.agent_sound, false);
                        }
                        if this
                            .ssh_prompt
                            .as_ref()
                            .is_some_and(|(_, session, prompt)| {
                                !session.ssh_prompt_is_current(prompt)
                            })
                        {
                            this.ssh_prompt = None;
                            changed = true;
                        }
                        if this
                            .ssh_password_prompt
                            .as_ref()
                            .is_some_and(|(_, session, prompt)| {
                                !session.ssh_password_prompt_is_current(prompt)
                                    || this.lock_state.lock_view.is_some()
                            })
                        {
                            this.ssh_password_prompt = None;
                            this.ssh_password.zeroize();
                            if this.active_input == ActiveTextInput::SshPassword {
                                this.active_input = ActiveTextInput::None;
                            }
                            changed = true;
                        }
                        if this.ssh_prompt.is_none()
                            && this.ssh_password_prompt.is_none()
                            && this.lock_state.lock_view.is_none()
                            && this.layout.active_modal.is_none()
                            && this.dialog_state.window_dialog.is_none()
                            && !this.explorer_dialog_open(cx)
                            && !this.files_panel.read(cx).operation_open()
                        {
                            let mut reset_input_caret = false;
                            for tab in &this.tabs {
                                let session = &tab.primary_view.read(cx).session;
                                while let Ok(prompt) = session.ssh_host_key_prompts().try_recv() {
                                    if session.ssh_prompt_is_current(&prompt) {
                                        this.ssh_prompt =
                                            Some((tab.title.clone(), session.clone(), prompt));
                                        changed = true;
                                        break;
                                    }
                                }
                                if this.ssh_prompt.is_some() {
                                    break;
                                }
                                while let Ok(prompt) = session.ssh_password_prompts().try_recv() {
                                    if session.ssh_password_prompt_is_current(&prompt) {
                                        this.ssh_password.zeroize();
                                        this.ssh_remember_password = false;
                                        this.active_input = ActiveTextInput::SshPassword;
                                        this.edit_field = ActiveTextInput::None;
                                        reset_input_caret = true;
                                        this.ssh_password_prompt =
                                            Some((tab.title.clone(), session.clone(), prompt));
                                        changed = true;
                                        break;
                                    }
                                }
                                if this.ssh_password_prompt.is_some() {
                                    break;
                                }
                            }
                            if reset_input_caret {
                                this.reset_caret();
                            }
                        }
                        if this.lock_state.lock_view.is_some() {
                            changed = true;
                        }
                        if this.active_input != ActiveTextInput::None {
                            this.input_caret.tick();
                            changed = true;
                        }
                        // Current-workspace terminal views receive the same
                        // single tick outside the lease (their find-bar carets
                        // are the only caret state they own).
                        find_caret_views = this
                            .tabs
                            .iter()
                            .map(|tab| tab.primary_view.clone())
                            .collect();
                        if changed {
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
                // Poll panels outside the Workbench update lease so their host
                // callbacks can read the active tab, settings and terminal cwd.
                monitor_tick.update(cx, |panel, pcx| panel.poll(pcx));
                let tunnels_changed = tunnels_tick.update(cx, |panel, pcx| {
                    let changed = panel.poll_tunnels(pcx);
                    if changed {
                        pcx.notify();
                    }
                    changed
                });
                if tunnels_changed {
                    let _ = weak.update(cx, |_, cx| cx.notify());
                }
                files_tick.update(cx, |panel, pcx| panel.poll(pcx));
                // Panel and terminal find-bar carets flip on the same single
                // tick through one uniform list (no private timers).
                caret_ticks.tick(&find_caret_views, cx);
            }
        })
        .detach();

        cx.spawn(async move |weak: gpui::WeakEntity<Self>, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let enabled = weak
                    .update(cx, |wb, _| wb.window_opacity_supported)
                    .unwrap_or(false);
                if !enabled {
                    if weak.update(cx, |_, _| {}).is_err() {
                        break;
                    }
                    continue;
                }
                let idle = cx
                    .background_executor()
                    .spawn(async { crate::shell::lock::system_idle_millis() })
                    .await;
                let alive = weak
                    .update(cx, |wb, cx| {
                        let supported = idle.is_some();
                        if wb.lock_state.idle_lock_supported != supported {
                            wb.lock_state.idle_lock_supported = supported;
                            cx.notify();
                        }
                        let timeout = wb.lock_state.lock_settings.idle_minutes;
                        if timeout > 0
                            && wb.lock_state.lock_view.is_none()
                            && idle.is_some_and(|ms| u64::from(ms) >= u64::from(timeout) * 60_000)
                        {
                            if let Some(handle) = wb.main_window_handle {
                                cx.defer(move |app| {
                                    let _ = handle.update(app, |wb, window, wcx| {
                                        if wb.lock_state.lock_view.is_none()
                                            && wb.lock_state.lock_settings.idle_minutes > 0
                                        {
                                            wb.request_idle_lock(window, wcx);
                                        }
                                    });
                                });
                            }
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();

        let log_dir = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join(".metroterm");
        // The `settings.json` `log` section wins over the legacy `log-settings.json`.
        let log_section = Self::read_settings_file()
            .ok()
            .flatten()
            .and_then(|s| s.log);
        let (logger, log_error) = match AppLogger::load_preferred(log_dir.clone(), log_section) {
            Ok(logger) => (logger, String::new()),
            Err(err) => (
                AppLogger::default_for(log_dir),
                i18n_args(
                    "Failed to read log settings: {err}",
                    &[("err", &err.to_string())],
                ),
            ),
        };
        let log_draft = logger.settings.clone();
        if log_error.is_empty() {
            if let Err(err) = logger.record(LogLevel::Info, "app", "Application started") {
                eprintln!("Log write failed: {err}");
            }
        }
        set_language(Language::English);
        let mut workbench = Self {
            focus_handle: cx.focus_handle(),
            layout,
            theme,
            explorer_panel,
            session_panel,
            files_panel,
            sender_panel,
            monitor_panel,
            snippets: default_snippets(),
            tabs: Vec::new(),
            active_tab_idx: 0,
            dock_panes: DockWorkspacePanes::default(),
            panel_registry,
            status_message: "Empty panel closed".to_owned(),
            palette_query: String::new(),
            snippet_draft_title: String::new(),
            snippet_draft_command: String::new(),
            draft_state: draft_state::DraftState::new(),
            proxy_state: proxy_state::ProxyState::new(),
            draft_session_proxy_remember: false,
            spawn_real_pty,
            preferences: preferences::PreferencesState::new(DEFAULT_TERMINAL_FONT_LIGATURES),
            mcp: mcp_control::McpControl::default(),
            requested_decorations: None,
            native_decorations_active: false,
            native_window_title: String::new(),
            preferences_draft: PreferencesDraft {
                mcp: term_mcp::McpConfig::default(),
                lock_skip_prompt: false,
                lock_idle_minutes: 0,
                agent_sound_choice: crate::shell::agent::AgentSound::default(),
                agent_sound: crate::shell::agent::AgentSound::default(),
                native_titlebar: false,
                window_opacity: 100,
                language: Language::English,
                theme: initial_theme,
                ui_font: None,
                ui_font_size: default_ui_font_size(),
                font_size_px: MetroTheme::for_mode(initial_theme)
                    .metrics
                    .terminal_font_size,
                ligatures: DEFAULT_TERMINAL_FONT_LIGATURES,
                terminal_font: None,
                terminal_scheme_path: String::new(),
                bold_text: true,
                cursor_blink: true,
                cursor_style: 0,
                scrollback_lines: term_core::TerminalSessionHandle::DEFAULT_SCROLLBACK_LINES as u32,
                background_opacity: 100,
            },
            active_input: ActiveTextInput::None,
            ime_field: ActiveTextInput::None,
            ime_marked: None,
            number_draft: None,
            mono_font_family: SharedString::from(BUNDLED_TERMINAL_FONT_FAMILY),
            edit_field: ActiveTextInput::None,
            edit_anchor: 0,
            edit_cursor: 0,
            edit_dragging: false,
            text_viewports: RefCell::new(HashMap::new()),
            input_caret: term_ui::CaretBlink::new(),
            menu_state: menu_state::MenuState::new(),
            hovered_scrollbar: None,
            native_workbench_popup_open: false,
            tunnels_panel,
            pane_settings_bounds: Rc::new(RefCell::new(HashMap::new())),
            pane_split_spans: RefCell::new(HashMap::new()),
            scrolls: scroll_state::ScrollState::new(),
            active_popover: None,
            dialog_state: dialog_state::DialogState::new(),
            last_window_bounds: None,
            main_window_size: None,
            focus_options: FocusOptions::default(),
            focus_runtime: None,
            main_window_handle: None,
            focus_top_supported: false,
            drag_target: None,
            next_tab_seq: 1,
            windows: vec![WorkWindow {
                name: "Window 1".into(),
                state: None,
            }],
            current_window: 0,
            ssh_prompt: None,
            ssh_password_prompt: None,
            ssh_password: Zeroizing::new(String::new()),
            ssh_remember_password: false,
            save_in_progress: false,
            save_epoch: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            pending_export: None,
            pending_close_tabs: Vec::new(),
            pending_close_workspace: 0,
            window_name_draft: String::new(),
            default_session: None,
            default_ssh_port: 22,
            default_shell: String::new(),
            terminal_split: None,
            split_zoomed: false,
            terminal_split_bounds: Rc::new(RefCell::new(HashMap::new())),
            terminal_more_anchor: None,
            terminal_more_target: None,
            terminal_context_target: None,
            terminal_context_pos: (0.0, 0.0),
            tmux_prefix: ShortcutPrefix::default(),
            tmux_resize_repeat: None,
            persistence_blocked: false,
            persistence_slot,
            persistence_wake,
            logger,
            log_draft,
            log_error,
            log_level_open: false,
            font_select_open: false,
            ui_font_select_open: false,
            lock_state: lock_state::LockState::new(),
        };

        // Restore profiles and layout, not live PTYs or scrollback.
        if !workbench.restore_workspaces(cx) {
            workbench.spawn_tab_from_profile(ConnectionProfile::local_default(), cx);
            if !workbench.persistence_blocked {
                workbench.status_message = "空 面板已关闭".to_owned();
            }
        }
        workbench.reset_session_draft();
        // `settings.json`'s `lock` section wins; `lock.json` remains the fallback
        // until the first successful save migrates it away.
        let lock_result = match Self::read_settings_file() {
            Err(e) => Err(e),
            Ok(Some(settings)) => match settings.lock {
                Some(lock) => Ok(lock),
                None => Self::load_legacy_lock(),
            },
            Ok(None) => Self::load_legacy_lock(),
        };
        match lock_result {
            Ok(settings) => {
                if settings.locked && settings.has_password() {
                    workbench.lock_state.lock_view = Some(LockView::Locked);
                    workbench.active_input = ActiveTextInput::LockPassword;
                }
                workbench.lock_state.lock_settings = settings;
            }
            Err(e) => {
                workbench.lock_state.lock_view = Some(LockView::Locked);
                workbench.lock_state.lock_broken = true;
                workbench.lock_state.lock_error =
                    format!("锁屏配置无法读取：{e}。请退出应用并检查 ~/.metroterm/settings.json。");
            }
        }
        match mcp_control::load_config() {
            Ok(config) => {
                workbench.mcp.config = config;
                if workbench.mcp.config.enabled
                    && workbench.lock_state.lock_view.is_none()
                    && !workbench.lock_state.lock_broken
                {
                    let config = workbench.mcp.config.clone();
                    workbench.start_desktop_mcp_config(config, cx);
                }
            }
            Err(error) => {
                workbench.mcp.error = Some(error);
            }
        }
        workbench.preferences_draft.mcp = workbench.mcp.config.clone();
        workbench.preferences_draft.lock_skip_prompt =
            workbench.lock_state.lock_settings.skip_prompt;
        workbench.preferences_draft.lock_idle_minutes =
            workbench.lock_state.lock_settings.idle_minutes;
        workbench
    }

    pub fn screen_locked(&self) -> bool {
        self.lock_state.lock_view.is_some()
    }

    pub(in crate::shell) fn apply_preferences(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let draft = self.preferences_draft.clone();
        // Validate first: an invalid scheme must not partially apply the other settings.
        let scheme = match Self::read_terminal_scheme(&draft.terminal_scheme_path) {
            Ok(scheme) => scheme,
            Err(error) => return Some(error),
        };
        if let Err(error) = draft.mcp.validate() {
            return Some(error.to_owned());
        }
        if self.lock_state.lock_settings.skip_prompt != draft.lock_skip_prompt
            || self.lock_state.lock_settings.idle_minutes != draft.lock_idle_minutes
        {
            let mut lock = self.lock_state.lock_settings.clone();
            lock.skip_prompt = draft.lock_skip_prompt;
            lock.idle_minutes = draft.lock_idle_minutes.min(1440);
            if let Err(error) = Self::save_lock_settings(&lock) {
                return Some(error);
            }
            self.lock_state.lock_settings = lock;
        }
        if !mcp_control::same_config(&self.mcp.config, &draft.mcp) {
            if let Err(error) = mcp_control::save_config(&draft.mcp) {
                return Some(error);
            }
            self.stop_read_only_mcp(cx);
            self.mcp.config = draft.mcp.clone();
            if draft.mcp.enabled {
                self.start_desktop_mcp_config(draft.mcp.clone(), cx);
            }
        }
        let normalize_font = |font: &Option<String>| {
            font.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        self.ui_font = normalize_font(&draft.ui_font);
        self.ui_font_size = draft.ui_font_size.clamp(10, 16);
        Self::set_ui_font_override(self.ui_font.clone());
        term_ui::set_ui_font_size(self.ui_font_size);
        self.theme.metrics.ui_font_size = self.ui_font_size as f32;
        self.theme.metrics.ui_font_small = (self.ui_font_size as f32 * 11.0 / 12.0).round();
        dismiss_metro_tooltips(cx);
        self.native_titlebar = draft.native_titlebar;
        self.agent_sound = draft.agent_sound;
        self.agent_sound_choice = if draft.agent_sound != crate::shell::agent::AgentSound::Off {
            draft.agent_sound
        } else {
            draft.agent_sound_choice
        };
        let language_changed = self.language != draft.language;
        self.language = draft.language;
        set_language(draft.language);
        if language_changed {
            dismiss_metro_tooltips(cx);
            for tab in &self.tabs {
                tab.primary_view.update(cx, |_, cx| cx.notify());
            }
            for workspace in &self.windows {
                if let Some(state) = &workspace.state {
                    for tab in &state.tabs {
                        tab.primary_view.update(cx, |_, cx| cx.notify());
                    }
                }
            }
        }
        if self.layout.theme_mode != draft.theme {
            self.set_theme_mode(draft.theme, cx);
        }
        if (self.layout.font_size_px - draft.font_size_px).abs() > f32::EPSILON {
            self.update_terminal_font_size(draft.font_size_px - self.layout.font_size_px, cx);
        }
        if self.font_ligatures != draft.ligatures {
            self.toggle_font_ligatures(cx);
        }
        self.terminal_font = normalize_font(&draft.terminal_font);
        self.terminal_scheme_path = scheme
            .as_ref()
            .map(|_| draft.terminal_scheme_path.trim().to_owned());
        self.terminal_scheme_custom = scheme;
        self.bold_text = draft.bold_text;
        self.cursor_blink = draft.cursor_blink;
        self.cursor_style = draft.cursor_style.min(3);
        self.scrollback_lines = draft.scrollback_lines.clamp(1_000, 200_000);
        self.background_opacity = draft.background_opacity.clamp(50, 100);
        self.window_opacity = draft
            .window_opacity
            .clamp(opacity::MIN_WINDOW_OPACITY, opacity::MAX_WINDOW_OPACITY);
        self.apply_appearance_to_views(cx);
        self.persist_workspaces(cx);
        self.status_message = "首选项已保存".into();
        None
    }

    /// Validate without mutating live settings. The byte limit is enforced while reading,
    /// not after an arbitrarily large file has already been allocated.
    pub(in crate::shell) fn read_terminal_scheme(
        path: &str,
    ) -> Result<Option<TerminalScheme>, String> {
        use std::io::Read;
        const MAX_BYTES: u64 = 1024 * 1024;
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        if trimmed.len() > 1024 {
            return Err("Scheme path exceeds 1024 bytes".to_owned());
        }
        let metadata =
            std::fs::metadata(trimmed).map_err(|e| format!("Cannot inspect scheme file: {e}"))?;
        if !metadata.is_file() {
            return Err("Scheme path is not a regular file".to_owned());
        }
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // A file swapped for a FIFO after metadata must not block the UI at open.
            options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
        }
        let file = options
            .open(trimmed)
            .map_err(|e| format!("Cannot open scheme file: {e}"))?;
        if !file
            .metadata()
            .map_err(|e| format!("Cannot inspect scheme file: {e}"))?
            .is_file()
        {
            return Err("Scheme path is not a regular file".to_owned());
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("Cannot read scheme file: {e}"))?;
        if bytes.len() > MAX_BYTES as usize {
            return Err("Scheme file exceeds 1 MiB".to_owned());
        }
        let text =
            String::from_utf8(bytes).map_err(|_| "Scheme file is not valid UTF-8".to_owned())?;
        term_theme::itermcolors::parse_itermcolors(&text).map(Some)
    }

    /// On startup, invalid or missing files fall back to the theme scheme.
    fn load_itermcolors_scheme(path: &str) -> Option<TerminalScheme> {
        Self::read_terminal_scheme(path).ok().flatten()
    }

    /// Write the built-in palettes into `.metroterm/themes/` at startup so
    /// saved scheme paths and external tools can resolve them. Existing files
    /// are never overwritten.
    pub fn generate_builtin_terminal_themes() {
        let Some(home) = dirs::home_dir() else {
            return;
        };
        Self::generate_builtin_terminal_themes_in(&home.join(".metroterm").join("themes"));
    }

    fn generate_builtin_terminal_themes_in(base: &std::path::Path) {
        for (folder, name, scheme) in [
            (
                "black",
                "MetroTerm Dark.itermcolors",
                TerminalScheme::dark(),
            ),
            (
                "white",
                "MetroTerm Light.itermcolors",
                TerminalScheme::light(),
            ),
        ] {
            let dir = base.join(folder);
            let path = dir.join(name);
            if path.exists() {
                continue;
            }
            if std::fs::create_dir_all(&dir).is_err() {
                continue;
            }
            let text = term_theme::itermcolors::serialize_itermcolors(&scheme);
            let _ = std::fs::write(&path, text);
        }
    }

    pub(in crate::shell) fn restore_workspaces(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(path) = Self::persistence_path() else {
            return false;
        };
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // First run after the split: the legacy combined file still holds everything.
                let Some(legacy) = Self::legacy_persistence_path() else {
                    return false;
                };
                match std::fs::read(&legacy) {
                    Ok(bytes) => bytes,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
                    Err(e) => {
                        self.persistence_blocked = true;
                        self.status_message = format!("读取布局失败: {e}");
                        return false;
                    }
                }
            }
            Err(e) => {
                self.persistence_blocked = true;
                self.status_message = format!("读取布局失败: {e}");
                return false;
            }
        };
        let saved = serde_json::from_slice::<SavedWorkspaces>(&bytes);
        let Ok(saved) = saved else {
            self.persistence_blocked = true;
            self.status_message = "布局文件无效，已保留原文件且暂停保存".into();
            return false;
        };
        if saved.version != 1
            || saved.windows.is_empty()
            || saved.windows.len() > 32
            || saved.current_window >= saved.windows.len()
            || saved.windows.iter().any(|w| w.tabs.len() > 64)
        {
            self.persistence_blocked = true;
            self.status_message = "布局文件版本或内容无效，已保留原文件且暂停保存".into();
            return false;
        }
        // settings.json wins; otherwise the combined document (or defaults) seeds them.
        let settings = match Self::read_settings_file() {
            Ok(Some(settings)) => settings,
            Ok(None) => SavedSettings::from(&saved),
            Err(e) => {
                self.persistence_blocked = true;
                self.status_message = format!("{e}，已保留原文件且暂停保存");
                return false;
            }
        };
        self.main_window_size = saved.main_window_size.filter(|size| size.valid());
        self.focus_options = settings.focus_options.clone();
        self.snippets = settings.snippets.clone();
        let tunnels_state = PanelState::from_fragments(
            None,
            None,
            Some(serde_json::json!({ "tunnels": saved.tunnels })),
        );
        self.tunnels_panel.update(cx, |panel, pcx| {
            panel.restore(&tunnels_state);
            pcx.notify();
        });
        self.font_ligatures = settings.font_ligatures;
        self.ui_font = settings.ui_font.clone().filter(|name| {
            !name.trim().is_empty() && name.len() <= 256 && name.chars().all(|c| !c.is_control())
        });
        self.ui_font_size = settings.ui_font_size.clamp(10, 16);
        Self::set_ui_font_override(self.ui_font.clone());
        term_ui::set_ui_font_size(self.ui_font_size);
        self.terminal_font = settings.terminal_font.clone().filter(|name| {
            !name.trim().is_empty() && name.len() <= 256 && name.chars().all(|c| !c.is_control())
        });
        self.terminal_scheme_path = settings
            .terminal_scheme_path
            .clone()
            .filter(|path| !path.trim().is_empty() && path.len() <= 1024);
        self.terminal_scheme_custom = self
            .terminal_scheme_path
            .as_deref()
            .and_then(Self::load_itermcolors_scheme);
        self.bold_text = settings.bold_text;
        self.cursor_blink = settings.cursor_blink;
        self.cursor_style = if settings.cursor_style <= 3 {
            settings.cursor_style
        } else {
            0
        };
        self.scrollback_lines = settings.scrollback_lines.clamp(1_000, 200_000);
        self.background_opacity = settings.background_opacity.clamp(50, 100);
        self.window_opacity = settings
            .window_opacity
            .clamp(opacity::MIN_WINDOW_OPACITY, opacity::MAX_WINDOW_OPACITY);
        self.agent_sound = settings.agent_sound;
        self.agent_sound_choice = if settings.agent_sound != crate::shell::agent::AgentSound::Off {
            settings.agent_sound
        } else if settings.agent_sound_choice != crate::shell::agent::AgentSound::Off {
            settings.agent_sound_choice
        } else {
            crate::shell::agent::AgentSound::default()
        };
        self.language = settings.language;
        self.native_titlebar = settings.native_titlebar;
        self.proxy_state.global_proxy = settings.global_proxy.clone();
        self.proxy_state.global_proxy_username = settings.global_proxy_username.clone();
        // Preserve malformed references so credential lookup fails closed rather than
        // silently changing to the legacy per-connection password prompt.
        self.proxy_state.global_proxy_credential_id = settings.global_proxy_credential_id.clone();
        self.default_ssh_port = settings
            .default_ssh_port
            .filter(|p| *p > 0)
            .unwrap_or_else(|| {
                settings
                    .default_session
                    .as_ref()
                    .filter(|p| p.transport == TransportKind::Ssh && p.port > 0)
                    .map_or(22, |p| p.port)
            });
        self.default_shell = settings.default_shell.clone().unwrap_or_else(|| {
            settings
                .default_session
                .as_ref()
                .and_then(|p| p.shell.clone())
                .unwrap_or_default()
        });
        self.default_session = settings.default_session.clone();
        set_language(self.language);
        let explorer_state = PanelState::from_fragments(
            None,
            None,
            Some(serde_json::json!({
                "explorer": saved.explorer,
                "recent_profile_ids": saved.recent_profile_ids,
            })),
        );
        self.explorer_panel.update(cx, |panel, pcx| {
            panel.restore(&explorer_state);
            pcx.notify();
        });
        self.windows.clear();
        for w in saved.windows {
            self.layout = w.layout;
            self.layout.focus_mode = false; // focus sessions are transient, including legacy files
            self.layout.active_modal = None;
            self.layout.locked = false;
            self.layout.clamp_sizes();
            self.theme = MetroTheme::for_mode(self.layout.theme_mode);
            self.theme.metrics.ui_font_size = self.ui_font_size as f32;
            self.theme.metrics.ui_font_small = (self.ui_font_size as f32 * 11.0 / 12.0).round();
            self.dock_panes = w.dock_panes;
            let files_persisted = PanelState::from_fragments(
                None,
                Some(serde_json::Value::Object(w.panel_persisted.clone())),
                None,
            );
            self.files_panel.update(cx, |panel, pcx| {
                panel.restore(&files_persisted);
                pcx.notify();
            });
            self.tabs.clear();
            self.terminal_split = None;
            let mut remap = HashMap::new();
            let had_saved_tabs = !w.tabs.is_empty();
            for saved_tab in w.tabs {
                let saved_id = saved_tab.id.clone();
                let old_len = self.tabs.len();
                self.spawn_tab_from_profile(saved_tab.profile, cx);
                if self.tabs.len() > old_len {
                    let tab = &mut self.tabs[old_len];
                    if let Some(default_title) = saved_tab.default_title.filter(|s| !s.is_empty()) {
                        tab.default_title = default_title;
                    }
                    tab.title = saved_tab.title;
                    let title = tab.title.clone();
                    tab.primary_view.update(cx, |view, _| view.title = title);
                    remap.insert(saved_id, self.tabs[old_len].id.clone());
                }
            }
            if had_saved_tabs && self.tabs.is_empty() {
                self.spawn_tab_from_profile(ConnectionProfile::local_default(), cx);
            }
            self.active_tab_idx = w.active_tab_idx.min(self.tabs.len().saturating_sub(1));
            if let Some(mut tree) = w.terminal_split {
                if tree.remap(&remap) {
                    let mut leaves = Vec::new();
                    tree.all_ids(&mut leaves);
                    let unique: std::collections::HashSet<_> = leaves.iter().collect();
                    if unique.len() == leaves.len() && leaves.len() <= self.tabs.len() {
                        self.terminal_split = Some(tree);
                    }
                }
            }
            if self.terminal_split.is_none() {
                self.terminal_split = self
                    .tabs
                    .get(self.active_tab_idx)
                    .map(|t| TerminalSplit::leaf(t.id.clone()));
            }
            if let Some(tree) = &mut self.terminal_split {
                let mut present = Vec::new();
                tree.all_ids(&mut present);
                if let Some(active) = self.tabs.get(self.active_tab_idx).map(|t| t.id.clone()) {
                    let anchor = if tree.contains(&active) {
                        active.clone()
                    } else {
                        let mut leaves = Vec::new();
                        tree.leaves(&mut leaves);
                        leaves.first().cloned().unwrap_or(active.clone())
                    };
                    for tab in &self.tabs {
                        if !present.contains(&tab.id) {
                            tree.add_to_group(&anchor, tab.id.clone());
                        }
                    }
                    tree.select(&active);
                }
            }
            self.split_zoomed = w.split_zoomed;
            let state = self.take_workspace(cx);
            self.windows.push(WorkWindow {
                name: w.name,
                state: Some(state),
            });
        }
        self.current_window = saved.current_window;
        if let Some(state) = self.windows[self.current_window].state.take() {
            self.put_workspace(state, cx);
        }
        self.notify_filer_tab_changed(cx);
        // The draft must reflect the restored active workspace and global preferences,
        // not the initial theme, font size, language, or titlebar defaults.
        self.preferences_draft = self.preferences_draft_from(false);
        self.status_message = "已恢复工作区布局；终端已重新启动".into();
        true
    }

    /// Snapshot the global preferences into a settings draft. With
    /// `filter_builtin_scheme`, a builtin terminal-theme path collapses to
    /// the empty (default) path.
    pub(in crate::shell) fn preferences_draft_from(
        &self,
        filter_builtin_scheme: bool,
    ) -> PreferencesDraft {
        PreferencesDraft {
            mcp: self.mcp.config.clone(),
            lock_skip_prompt: self.lock_state.lock_settings.skip_prompt,
            lock_idle_minutes: self.lock_state.lock_settings.idle_minutes,
            agent_sound_choice: self.agent_sound_choice,
            agent_sound: self.agent_sound,
            native_titlebar: self.native_titlebar,
            window_opacity: self.window_opacity,
            language: self.language,
            theme: self.layout.theme_mode,
            ui_font: self.ui_font.clone(),
            ui_font_size: self.ui_font_size,
            font_size_px: self.layout.font_size_px,
            ligatures: self.font_ligatures,
            terminal_font: self.terminal_font.clone(),
            terminal_scheme_path: self
                .terminal_scheme_path
                .clone()
                .filter(|path| {
                    !filter_builtin_scheme
                        || !crate::shell::settings::appearance::is_builtin_terminal_theme_path(
                            std::path::Path::new(path),
                        )
                })
                .unwrap_or_default(),
            bold_text: self.bold_text,
            cursor_blink: self.cursor_blink,
            cursor_style: self.cursor_style,
            scrollback_lines: self.scrollback_lines,
            background_opacity: self.background_opacity,
        }
    }

    pub(in crate::shell) fn take_workspace(&mut self, cx: &mut App) -> WorkspaceState {
        let sender_state = self.sender_panel.read(cx).snapshot();
        self.sender_panel
            .update(cx, |panel, _| panel.restore(&PanelState::default()));
        let explorer_state = self.explorer_panel.read(cx).snapshot();
        self.explorer_panel
            .update(cx, |panel, _| panel.restore(&PanelState::default()));
        let session_state = self.session_panel.read(cx).snapshot();
        self.session_panel
            .update(cx, |panel, _| panel.restore(&PanelState::default()));
        let filer_state = self.files_panel.read(cx).snapshot();
        self.files_panel
            .update(cx, |panel, _| panel.restore(&PanelState::default()));
        WorkspaceState {
            layout: std::mem::take(&mut self.layout),
            dock_panes: std::mem::take(&mut self.dock_panes),
            tabs: std::mem::take(&mut self.tabs),
            active_tab_idx: std::mem::take(&mut self.active_tab_idx),
            filer_state,
            sender_state,
            terminal_split: self.terminal_split.take(),
            split_zoomed: std::mem::take(&mut self.split_zoomed),
            session_state,
            explorer_state,
        }
    }

    pub(in crate::shell) fn put_workspace(&mut self, state: WorkspaceState, cx: &mut App) {
        self.layout = state.layout;
        self.dock_panes = state.dock_panes;
        self.tabs = state.tabs;
        self.active_tab_idx = state.active_tab_idx;
        self.terminal_split = state.terminal_split;
        self.split_zoomed = state.split_zoomed;
        self.cancel_shortcut_prefix();
        self.tmux_resize_repeat = None;
        let session_state = state.session_state;
        self.session_panel.update(cx, |panel, pcx| {
            panel.restore(&session_state);
            pcx.notify();
        });
        let explorer_state = state.explorer_state;
        self.explorer_panel.update(cx, |panel, pcx| {
            panel.restore(&explorer_state);
            pcx.notify();
        });
        let filer_state = state.filer_state;
        self.files_panel.update(cx, |panel, pcx| {
            panel.restore(&filer_state);
            pcx.notify();
        });
        let sender_state = state.sender_state;
        self.sender_panel.update(cx, |panel, cx| {
            panel.restore(&sender_state);
            cx.notify();
        });
        self.theme = MetroTheme::for_mode(self.layout.theme_mode);
        self.theme.metrics.ui_font_size = self.ui_font_size as f32;
        self.theme.metrics.ui_font_small = (self.ui_font_size as f32 * 11.0 / 12.0).round();
    }

    /// All native and application exit entry points use the same confirmation.
    pub fn request_exit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.dialog_state.window_dialog, Some(WindowDialog::Exit)) {
            return;
        }
        self.ask_window_dialog(WindowDialog::Exit, window, cx);
    }
}

// Show real, installed shell executables rather than fabricated examples.
pub(in crate::shell) fn available_local_shells() -> Vec<String> {
    let mut candidates = Vec::new();
    if let Ok(text) = std::fs::read_to_string("/etc/shells") {
        candidates.extend(
            text.lines()
                .map(str::trim)
                .filter(|line| line.starts_with('/'))
                .map(str::to_owned),
        );
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for name in ["bash", "sh", "dash", "zsh", "fish", "tmux"] {
            if let Some(path) = std::env::split_paths(&paths)
                .map(|dir| dir.join(name))
                .find(|path| path.is_file())
            {
                candidates.push(path.to_string_lossy().into_owned());
            }
        }
    }
    candidates.retain(|path| std::path::Path::new(path).is_file());
    candidates.sort();
    candidates.dedup();
    candidates
}

#[cfg(test)]
mod terminal_scheme_tests {
    use super::*;

    fn sample_scheme_text() -> String {
        let mut out = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n",
        );
        for i in 0u8..16 {
            out.push_str(&format!(
                "\t<key>Ansi {i} Color</key>\n\t<dict>\n\t\t<key>Red Component</key>\n\t\t<real>{:.3}</real>\n\t\t<key>Green Component</key>\n\t\t<real>{:.3}</real>\n\t\t<key>Blue Component</key>\n\t\t<real>{:.3}</real>\n\t</dict>\n",
                f32::from(i) * 0.05,
                1.0 - f32::from(i) * 0.05,
                0.25
            ));
        }
        out.push_str(
            "\t<key>Background Color</key>\n\t<dict>\n\t\t<key>Red Component</key>\n\t\t<real>0.05</real>\n\t\t<key>Green Component</key>\n\t\t<real>0.06</real>\n\t\t<key>Blue Component</key>\n\t\t<real>0.08</real>\n\t</dict>\n",
        );
        out.push_str(
            "\t<key>Foreground Color</key>\n\t<dict>\n\t\t<key>Red Component</key>\n\t\t<real>0.9</real>\n\t\t<key>Green Component</key>\n\t\t<real>0.92</real>\n\t\t<key>Blue Component</key>\n\t\t<real>0.95</real>\n\t</dict>\n",
        );
        out.push_str("</dict>\n</plist>\n");
        out
    }

    #[test]
    fn itermcolors_load_valid_parses_and_failures_return_none() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("good.itermcolors");
        std::fs::write(&good, sample_scheme_text()).unwrap();
        assert!(
            Workbench::load_itermcolors_scheme(good.to_str().unwrap()).is_some(),
            "valid scheme must parse"
        );
        let bad = dir.path().join("bad.itermcolors");
        std::fs::write(&bad, "<plist><dict></dict></plist>").unwrap();
        assert!(
            Workbench::load_itermcolors_scheme(bad.to_str().unwrap()).is_none(),
            "scheme missing required colors must fail closed"
        );
        let missing = dir.path().join("missing.itermcolors");
        assert!(Workbench::load_itermcolors_scheme(missing.to_str().unwrap()).is_none());
        assert!(Workbench::load_itermcolors_scheme("").is_none());
    }

    #[test]
    fn itermcolors_validation_rejects_invalid_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let bad_utf8 = dir.path().join("invalid.itermcolors");
        std::fs::write(&bad_utf8, [0xff, 0xfe]).unwrap();
        assert!(Workbench::read_terminal_scheme(bad_utf8.to_str().unwrap()).is_err());
        assert!(Workbench::read_terminal_scheme(dir.path().to_str().unwrap()).is_err());
        assert!(Workbench::read_terminal_scheme(&"x".repeat(1025)).is_err());
        assert!(Workbench::read_terminal_scheme("  ").unwrap().is_none());
    }

    #[test]
    fn itermcolors_load_rejects_oversized_files() {
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("big.itermcolors");
        std::fs::write(&big, sample_scheme_text() + &" ".repeat(1024 * 1024 + 1)).unwrap();
        assert!(
            Workbench::load_itermcolors_scheme(big.to_str().unwrap()).is_none(),
            "files above the 1 MiB cap must be refused"
        );
    }

    #[test]
    fn builtin_theme_generation_creates_missing_files_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("themes");
        Workbench::generate_builtin_terminal_themes_in(&base);
        let dark = base.join("black").join("MetroTerm Dark.itermcolors");
        let light = base.join("white").join("MetroTerm Light.itermcolors");
        assert!(dark.is_file(), "dark palette must be generated");
        assert!(light.is_file(), "light palette must be generated");
        let text = std::fs::read_to_string(&dark).unwrap();
        assert_eq!(
            term_theme::itermcolors::parse_itermcolors(&text).unwrap(),
            TerminalScheme::dark(),
            "generated file must round-trip to the built-in palette"
        );
        let text = std::fs::read_to_string(&light).unwrap();
        assert_eq!(
            term_theme::itermcolors::parse_itermcolors(&text).unwrap(),
            TerminalScheme::light()
        );
        // Existing files are never overwritten.
        std::fs::write(&dark, "keep me").unwrap();
        Workbench::generate_builtin_terminal_themes_in(&base);
        assert_eq!(std::fs::read_to_string(&dark).unwrap(), "keep me");
    }
}
