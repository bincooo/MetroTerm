use super::*;

impl Workbench {
    /// Close native workbench popups if their parent moves, resizes or loses OS focus.
    pub fn observe_popup_parent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.observe_window_activation(window, |this, window, cx| {
            this.update_agent_viewed(window.is_window_active(), window.is_visible(), cx);
            if !window.is_window_active() {
                this.tmux_resize_repeat = None;
            } else if this.dialog_window.is_some() || this.native_confirmation_open {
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
        let explorer = ExplorerTree::default();
        let filer = FilerState::default();
        let filer_path_draft = filer.current_dir.display().to_string();
        let sender = SenderPanelState::default();
        let monitor = HostMonitorSampler::new_idle();

        // Periodic timer (530ms): drives input caret blink, Filer `Follow terminal` CWD sync, and Host Monitor sampling.
        cx.spawn(async move |weak: gpui::WeakEntity<Self>, cx| {
            let mut last_session_states = Vec::new();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let alive = weak
                    .update(cx, |this, cx| {
                        this.persist_workspaces();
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
                                    || this.lock_view.is_some()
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
                            && this.lock_view.is_none()
                            && this.layout.active_modal.is_none()
                            && this.window_dialog.is_none()
                            && this.explorer_dialog.is_none()
                            && this.filer_operation.is_none()
                        {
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
                        }
                        if this.lock_view.is_some() {
                            changed = true;
                        }
                        if this.active_input != ActiveTextInput::None {
                            this.input_caret_on = !this.input_caret_on;
                            changed = true;
                        }
                        if let Some((id, cwd)) = this.active_terminal_cwd_with_id(cx) {
                            if this.terminal_cwds.observe(
                                id,
                                cwd.clone(),
                                this.filer.follow_terminal,
                            ) && cwd != this.filer.current_dir
                            {
                                this.filer.navigate_to(cwd);
                                this.filer_path_draft =
                                    this.filer.current_dir.display().to_string();
                                changed = true;
                            }
                        }
                        this.poll_remote_filer(cx);
                        this.poll_remote_monitor(cx);
                        changed |= this.poll_tunnels(cx);
                        if this.local_monitor_allowed()
                            && this.is_dock_view_visible(DockPanelView::Monitor)
                            && !this.monitor.paused
                            && this
                                .monitor_next_at
                                .is_none_or(|next| Instant::now() >= next)
                        {
                            this.sample_monitor();
                            changed = true;
                        }
                        if changed {
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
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
                        if wb.idle_lock_supported != supported {
                            wb.idle_lock_supported = supported;
                            cx.notify();
                        }
                        let timeout = wb.lock_settings.idle_minutes;
                        if timeout > 0
                            && wb.lock_view.is_none()
                            && idle.is_some_and(|ms| u64::from(ms) >= u64::from(timeout) * 60_000)
                        {
                            if let Some(handle) = wb.main_window_handle {
                                cx.defer(move |app| {
                                    let _ = handle.update(app, |wb, window, wcx| {
                                        if wb.lock_view.is_none()
                                            && wb.lock_settings.idle_minutes > 0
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
                format!("日志配置读取失败：{err}"),
            ),
        };
        let log_draft = logger.settings.clone();
        if log_error.is_empty() {
            if let Err(err) = logger.record(LogLevel::Info, "app", "应用启动") {
                eprintln!("日志写入失败：{err}");
            }
        }
        set_language(Language::English);
        let mut workbench = Self {
            focus_handle: cx.focus_handle(),
            filer_focus_handle: cx.focus_handle(),
            terminal_cwds: TerminalCwdTracker::default(),
            layout,
            theme,
            explorer,
            explorer_filter: String::new(),
            filer,
            filer_path_draft,
            sender,
            monitor,
            remote_monitor: remote_monitor::RemoteMonitorState::default(),
            snippets: default_snippets(),
            tabs: Vec::new(),
            active_tab_idx: 0,
            dock_panes: DockWorkspacePanes::default(),
            panel_registry: {
                // Builtin panels plus the demo extension panel: adding a
                // panel is one `PanelPlugin` impl plus one `register` call.
                let mut registry = PanelRegistry::builtins();
                registry.register(Box::new(SystemInfoPanel));
                registry
            },
            monitor_interval_secs: 2,
            monitor_next_at: None,
            monitor_window_visible: false,
            monitor_visibility_subscription: None,
            status_message: "空 面板已关闭".to_owned(),
            palette_query: String::new(),
            draft_session_name: String::new(),
            draft_session_host: String::new(),
            draft_session_term: String::new(),
            draft_session_user: std::env::var("USER").unwrap_or_default(),
            draft_ssh_jumps: Vec::new(),
            editing_jump_index: None,
            draft_identity_file: String::new(),
            draft_ssh_password: Zeroizing::new(String::new()),
            draft_ssh_remember_password: false,
            draft_jump_passwords: Vec::new(),
            jump_user: std::env::var("USER").unwrap_or_default(),
            jump_host: String::new(),
            jump_port: "22".into(),
            jump_auth: SshAuthPreference::Auto,
            jump_identity_file: String::new(),
            jump_password: Zeroizing::new(String::new()),
            jump_remember_password: false,
            draft_default_shell: String::new(),
            draft_default_ssh_port: 22,
            draft_session_port: 22,
            draft_local_echo: false,
            draft_sftp_enabled: true,
            draft_serial: SerialSettings::default(),
            draft_proxy_kind: ProxyKind::None,
            draft_proxy_host: String::new(),
            draft_proxy_username: String::new(),
            proxy_test_password: Zeroizing::new(String::new()),
            global_proxy_test_target: "www.gstatic.com/generate_204".into(),
            draft_proxy_remember_password: false,
            draft_session_proxy_remember: false,
            draft_session_proxy_credential_id: None,
            session_proxy_save_seq: 0,
            draft_proxy_port: 1080,
            global_proxy: ProxySpec::None,
            global_proxy_username: None,
            global_proxy_credential_id: None,
            global_proxy_save_seq: 0,
            global_proxy_saving: false,
            draft_ssh_auth: SshAuthPreference::Auto,
            draft_transport: TransportKind::Ssh,
            spawn_real_pty,
            font_ligatures: DEFAULT_TERMINAL_FONT_LIGATURES,
            ui_font: None,
            ui_font_size: default_ui_font_size(),
            terminal_font: None,
            terminal_scheme_path: None,
            terminal_scheme_custom: None,
            bold_text: true,
            cursor_blink: true,
            cursor_style: 0,
            scrollback_lines: metroterm_session::TerminalSessionHandle::DEFAULT_SCROLLBACK_LINES
                as u32,
            background_opacity: 100,
            window_opacity: 100,
            window_opacity_supported: false,
            applied_window_opacity: None,
            agent_sound: crate::shell::agent::AgentSound::default(),
            agent_sound_choice: crate::shell::agent::AgentSound::default(),
            mcp: mcp_control::McpControl::default(),
            language: Language::English,
            native_titlebar: false,
            requested_decorations: None,
            native_decorations_active: false,
            native_window_title: String::new(),
            preferences_draft: PreferencesDraft {
                mcp: metroterm_mcp::McpConfig::default(),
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
                scrollback_lines: metroterm_session::TerminalSessionHandle::DEFAULT_SCROLLBACK_LINES
                    as u32,
                background_opacity: 100,
            },
            active_input: ActiveTextInput::None,
            ime_field: ActiveTextInput::None,
            ime_marked: None,
            number_draft: None,
            mono_font_family: SharedString::from(BUNDLED_TERMINAL_FONT_FAMILY),
            sender_cursor: 0,
            edit_field: ActiveTextInput::None,
            edit_anchor: 0,
            edit_cursor: 0,
            edit_dragging: false,
            text_viewports: RefCell::new(HashMap::new()),
            input_caret_on: true,
            open_menu: None,
            top_menu_bounds: std::array::from_fn(|_| Rc::new(Cell::new(None))),
            native_submenu_generation: 0,
            open_submenu: None,
            hovered_menu_code: None,
            hovered_stepper: None,
            hovered_filer_resizer: None,
            hovered_scrollbar: None,
            sender_target_bounds: Rc::new(Cell::new(None)),
            monitor_interval_bounds: Rc::new(Cell::new(None)),
            sender_select_scroll: SelectScrollState::default(),
            monitor_select_scroll: SelectScrollState::default(),
            native_workbench_popup_open: false,
            monitor_search_open: false,
            monitor_query: String::new(),
            monitor_sort_memory: false,
            monitor_selected_process: None,
            monitor_process_target: None,
            pending_monitor_signal: None,
            monitor_process_pos: (0.0, 0.0),
            filer_more_bounds: Rc::new(Cell::new(None)),
            filer_row_context: None,
            filer_row_context_pos: (0.0, 0.0),
            filer_operation: None,
            filer_operation_owner: None,
            filer_operation_paths: Vec::new(),
            filer_operation_snapshots: Vec::new(),
            filer_operation_directory: None,
            filer_batch_in_progress: false,
            filer_context_tab: None,
            remote_filer: remote_filer::RemoteFilerState::default(),
            remote_transfer: remote_transfer::RemoteTransferState::default(),
            tunnels: tunnels::State::default(),
            filer_operation_text: String::new(),
            pane_settings_bounds: Rc::new(RefCell::new(HashMap::new())),
            pane_split_spans: RefCell::new(HashMap::new()),
            scroll_explorer: ScrollHandle::new(),
            scroll_sessions: ScrollHandle::new(),
            scroll_filer_v: ScrollHandle::new(),
            scroll_filer_h: ScrollHandle::new(),
            pane_tab_scroll: RefCell::new(HashMap::new()),
            status_workspace_scroll: ScrollHandle::new(),
            status_workspace_active: Cell::new(None),
            scroll_monitor: ScrollHandle::new(),
            scroll_sender: ScrollHandle::new(),
            #[cfg(test)]
            sender_number_bounds: [Rc::new(Cell::new(None)), Rc::new(Cell::new(None))],
            scroll_snippets: ScrollHandle::new(),
            menu_anim_seq: 1,
            active_popover: None,
            dialog_window: None,
            suspended_dialogs: Vec::new(),
            confirmation_window: None,
            confirmation_saved_input: ActiveTextInput::None,
            last_window_bounds: None,
            main_window_size: None,
            focus_options: FocusOptions::default(),
            focus_runtime: None,
            main_window_handle: None,
            focus_menu_revealed: false,
            focus_top_supported: false,
            drag_target: None,
            next_tab_seq: 1,
            windows: vec![WorkWindow {
                name: "Window 1".into(),
                state: None,
            }],
            current_window: 0,
            window_menu_x: 0.0,
            window_menu_y: 0.0,
            window_dialog: None,
            native_confirmation_open: false,
            confirmation_generation: 0,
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
            explorer_context_target: None,
            explorer_context_pos: (0.0, 0.0),
            explorer_dialog: None,
            explorer_name_draft: String::new(),
            hovered_profile: None,
            selected_profile: None,
            selected_folder: None,
            draft_parent_folder: None,
            editing_profile_id: None,
            saving_as_profile: None,
            recent_profile_ids: Vec::new(),
            editing_defaults: false,
            default_session: None,
            default_ssh_port: 22,
            default_shell: String::new(),
            terminal_split: None,
            split_zoomed: false,
            terminal_split_bounds: Rc::new(RefCell::new(HashMap::new())),
            terminal_more_anchor: None,
            terminal_more_target: None,
            terminal_context_target: None,
            session_list_context_target: None,
            session_list_context_pos: (0.0, 0.0),
            filer_blank_context_pos: (0.0, 0.0),
            terminal_context_pos: (0.0, 0.0),
            tmux_prefix: ShortcutPrefix::default(),
            tmux_resize_repeat: None,
            persistence_last: None,
            persistence_blocked: false,
            logger,
            log_draft,
            log_error,
            log_level_open: false,
            font_select_open: false,
            ui_font_select_open: false,
            lock_settings: metroterm_lock::LockSettings::default(),
            idle_lock_supported: false,
            lock_view: None,
            lock_error: String::new(),
            lock_broken: false,
            lock_password: String::new(),
            lock_confirm: String::new(),
            lock_current: String::new(),
            lock_field_visible: [false; 3],
            lock_skip_prompt: false,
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
                    workbench.lock_view = Some(LockView::Locked);
                    workbench.active_input = ActiveTextInput::LockPassword;
                }
                workbench.lock_settings = settings;
            }
            Err(e) => {
                workbench.lock_view = Some(LockView::Locked);
                workbench.lock_broken = true;
                workbench.lock_error =
                    format!("锁屏配置无法读取：{e}。请退出应用并检查 ~/.metroterm/settings.json。");
            }
        }
        match mcp_control::load_config() {
            Ok(config) => {
                workbench.mcp.config = config;
                if workbench.mcp.config.enabled
                    && workbench.lock_view.is_none()
                    && !workbench.lock_broken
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
        workbench.preferences_draft.lock_skip_prompt = workbench.lock_settings.skip_prompt;
        workbench.preferences_draft.lock_idle_minutes = workbench.lock_settings.idle_minutes;
        workbench
    }

    pub fn screen_locked(&self) -> bool {
        self.lock_view.is_some()
    }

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

    fn load_legacy_lock() -> Result<metroterm_lock::LockSettings, String> {
        Self::lock_path()
            .and_then(|path| metroterm_lock::LockSettings::load(&path).map_err(|e| e.to_string()))
    }

    /// The standalone `lock.json` is migrated into `settings.json`'s `lock` section.
    pub(in crate::shell) fn save_lock_settings(
        settings: &metroterm_lock::LockSettings,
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
    fn remove_legacy_configs(dir: &std::path::Path) {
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
            || !tunnels::State::validate_saved(&saved.tunnels)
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
        filer: &FilerState,
        split: (&Option<TerminalSplit>, bool),
    ) -> SavedWorkspace {
        let mut layout = layout.clone();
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
            filer_follow_terminal: filer.follow_terminal,
            terminal_split: split.0.clone(),
            split_zoomed: split.1,
        }
    }

    pub fn persist_workspaces(&mut self) {
        if self.persistence_blocked {
            self.status_message = "布局文件无效，已保留原文件且暂停保存".into();
            return;
        }
        let Some(path) = Self::persistence_path() else {
            self.status_message =
                tr("Cannot locate the configuration directory; settings were not saved.")
                    .to_owned();
            return;
        };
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
                        &self.filer,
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
                        &state.filer,
                        (&state.terminal_split, state.split_zoomed),
                    )
                }
            })
            .collect();
        let saved = SavedWorkspaces {
            version: 1,
            current_window: self.current_window,
            explorer: self.explorer.clone(),
            recent_profile_ids: self.recent_profile_ids.clone(),
            windows,
            main_window_size: self.main_window_size,
            tunnels: self.tunnels.saved(),
            settings: PersistedSettings {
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
                global_proxy: self.global_proxy.clone(),
                global_proxy_username: self.global_proxy_username.clone(),
                global_proxy_credential_id: self.global_proxy_credential_id.clone(),
                default_session: self.default_session.clone(),
                default_ssh_port: Some(self.default_ssh_port),
                default_shell: Some(self.default_shell.clone()),
            },
        };
        // Split the combined document into sessions.json + settings.json; the
        // settings file carries the migrated lock/mcp/log sections.
        let mut settings = SavedSettings::from(&saved);
        let sessions = SavedSessions::from(saved);
        settings.lock = Some(self.lock_settings.clone());
        settings.mcp = Some(self.mcp.config.clone());
        settings.log = Some(self.logger.settings.clone());
        let Ok(session_bytes) = serde_json::to_vec_pretty(&sessions) else {
            self.status_message =
                tr("Could not serialize configuration; settings were not saved.").to_owned();
            return;
        };
        let Ok(settings_bytes) = serde_json::to_vec_pretty(&settings) else {
            self.status_message =
                tr("Could not serialize configuration; settings were not saved.").to_owned();
            return;
        };
        let mut fingerprint = session_bytes.clone();
        fingerprint.push(0x1e);
        fingerprint.extend_from_slice(&settings_bytes);
        if self.persistence_last.as_ref() == Some(&fingerprint) {
            return;
        }
        let Some(dir) = path.parent() else {
            return;
        };
        let settings_path = dir.join("settings.json");
        let result = (|| -> std::io::Result<()> {
            Self::write_private_json(&path, &session_bytes)?;
            Self::write_private_json(&settings_path, &settings_bytes)?;
            Self::remove_legacy_configs(dir);
            Ok(())
        })();
        match result {
            Ok(()) => self.persistence_last = Some(fingerprint),
            Err(err) => {
                self.status_message = format!("保存布局失败: {err}");
                log::error!("saving workspaces: {err}");
            }
        }
    }

    /// Applies the Settings-dialog draft to the workbench (the Save button path):
    /// language/theme/font-size/ligatures plus the terminal appearance preferences.
    /// Persists everything and returns the scheme-import error, if any.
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
        if self.lock_settings.skip_prompt != draft.lock_skip_prompt
            || self.lock_settings.idle_minutes != draft.lock_idle_minutes
        {
            let mut lock = self.lock_settings.clone();
            lock.skip_prompt = draft.lock_skip_prompt;
            lock.idle_minutes = draft.lock_idle_minutes.min(1440);
            if let Err(error) = Self::save_lock_settings(&lock) {
                return Some(error);
            }
            self.lock_settings = lock;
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
        metroterm_ui::set_ui_font_size(self.ui_font_size);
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
        self.persist_workspaces();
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
        metroterm_theme::itermcolors::parse_itermcolors(&text).map(Some)
    }

    /// On startup, invalid or missing files fall back to the theme scheme.
    fn load_itermcolors_scheme(path: &str) -> Option<TerminalScheme> {
        Self::read_terminal_scheme(path).ok().flatten()
    }

    /// Write the built-in palettes into `.metroterm/themes/` at startup so
    /// saved scheme paths and external tools can resolve them. Existing files
    /// are never overwritten.
    pub(crate) fn generate_builtin_terminal_themes() {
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
            let text = metroterm_theme::itermcolors::serialize_itermcolors(&scheme);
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
            || !tunnels::State::validate_saved(&saved.tunnels)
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
        self.tunnels.restore(saved.tunnels);
        self.font_ligatures = settings.font_ligatures;
        self.ui_font = settings.ui_font.clone().filter(|name| {
            !name.trim().is_empty() && name.len() <= 256 && name.chars().all(|c| !c.is_control())
        });
        self.ui_font_size = settings.ui_font_size.clamp(10, 16);
        Self::set_ui_font_override(self.ui_font.clone());
        metroterm_ui::set_ui_font_size(self.ui_font_size);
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
        self.global_proxy = settings.global_proxy.clone();
        self.global_proxy_username = settings.global_proxy_username.clone();
        // Preserve malformed references so credential lookup fails closed rather than
        // silently changing to the legacy per-connection password prompt.
        self.global_proxy_credential_id = settings.global_proxy_credential_id.clone();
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
        self.explorer = saved.explorer;
        let mut restored_recent = Vec::new();
        for id in saved.recent_profile_ids.into_iter().take(64) {
            if restored_recent.len() >= 6 {
                break;
            }
            if self.explorer.profiles.iter().any(|p| p.id == id) && !restored_recent.contains(&id) {
                restored_recent.push(id);
            }
        }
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
            self.filer = FilerState::default();
            self.filer.follow_terminal = w.filer_follow_terminal;
            self.filer_path_draft = self.filer.current_dir.display().to_string();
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
            let state = self.take_workspace();
            self.windows.push(WorkWindow {
                name: w.name,
                state: Some(state),
            });
        }
        self.recent_profile_ids = restored_recent;
        self.current_window = saved.current_window;
        if let Some(state) = self.windows[self.current_window].state.take() {
            self.put_workspace(state);
        }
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
            lock_skip_prompt: self.lock_settings.skip_prompt,
            lock_idle_minutes: self.lock_settings.idle_minutes,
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

    pub(in crate::shell) fn take_workspace(&mut self) -> WorkspaceState {
        WorkspaceState {
            layout: std::mem::take(&mut self.layout),
            dock_panes: std::mem::take(&mut self.dock_panes),
            tabs: std::mem::take(&mut self.tabs),
            active_tab_idx: std::mem::take(&mut self.active_tab_idx),
            filer: std::mem::take(&mut self.filer),
            filer_path_draft: std::mem::take(&mut self.filer_path_draft),
            sender: std::mem::take(&mut self.sender),
            terminal_cwds: std::mem::take(&mut self.terminal_cwds),
            terminal_split: self.terminal_split.take(),
            split_zoomed: std::mem::take(&mut self.split_zoomed),
            explorer_filter: std::mem::take(&mut self.explorer_filter),
            sender_cursor: std::mem::take(&mut self.sender_cursor),
        }
    }

    pub(in crate::shell) fn put_workspace(&mut self, state: WorkspaceState) {
        self.layout = state.layout;
        self.dock_panes = state.dock_panes;
        self.tabs = state.tabs;
        self.active_tab_idx = state.active_tab_idx;
        self.filer = state.filer;
        self.filer_path_draft = state.filer_path_draft;
        self.sender = state.sender;
        self.terminal_cwds = state.terminal_cwds;
        self.terminal_split = state.terminal_split;
        self.split_zoomed = state.split_zoomed;
        self.cancel_shortcut_prefix();
        self.tmux_resize_repeat = None;
        self.explorer_filter = state.explorer_filter;
        self.sender_cursor = state.sender_cursor;
        self.theme = MetroTheme::for_mode(self.layout.theme_mode);
        self.theme.metrics.ui_font_size = self.ui_font_size as f32;
        self.theme.metrics.ui_font_small = (self.ui_font_size as f32 * 11.0 / 12.0).round();
    }

    /// All native and application exit entry points use the same confirmation.
    pub fn request_exit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.window_dialog, Some(WindowDialog::Exit)) {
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
            metroterm_theme::itermcolors::parse_itermcolors(&text).unwrap(),
            TerminalScheme::dark(),
            "generated file must round-trip to the built-in palette"
        );
        let text = std::fs::read_to_string(&light).unwrap();
        assert_eq!(
            metroterm_theme::itermcolors::parse_itermcolors(&text).unwrap(),
            TerminalScheme::light()
        );
        // Existing files are never overwritten.
        std::fs::write(&dark, "keep me").unwrap();
        Workbench::generate_builtin_terminal_themes_in(&base);
        assert_eq!(std::fs::read_to_string(&dark).unwrap(), "keep me");
    }
}
