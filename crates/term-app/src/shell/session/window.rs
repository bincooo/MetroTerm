//! 窗口与工作区操作：新建、切换、移动标签、关闭确认与标签派生。

use super::*;

impl Workbench {
    /// Transfer a live entity into the active group of a different workspace.
    /// Authentication prompts and running Sender plans are intentionally not moved.
    pub(in crate::shell) fn move_tab_to_workspace(
        &mut self,
        drag: &TerminalTabDrag,
        target: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lock_state.lock_view.is_some()
            || self.dialog_state.window_dialog.is_some()
            || self.explorer_dialog_open(cx)
            || self.layout.active_modal.is_some()
            || self.ssh_prompt.is_some()
            || self.ssh_password_prompt.is_some()
            || drag.workspace != self.current_window
            || target == self.current_window
        {
            return;
        }
        if self.sender_is_running(cx) {
            self.status_message =
                i18n("Stop the Sender before moving a tab between workspaces.").to_owned();
            cx.notify();
            return;
        }
        let Some(idx) = self.tabs.iter().position(|tab| tab.id == drag.id) else {
            return;
        };
        if self.tabs[idx].primary_view.read(cx).session.runtime_state()
            == SessionRuntimeState::Connecting
        {
            self.status_message =
                i18n("Wait for the connection to finish before moving the tab.").to_owned();
            cx.notify();
            return;
        }
        let Some(destination) = self.windows.get(target).and_then(|w| w.state.as_ref()) else {
            return;
        };
        if term_sender::snapshot_is_running(&destination.sender_state) {
            self.status_message =
                i18n("Stop the Sender before moving a tab between workspaces.").to_owned();
            cx.notify();
            return;
        }
        if destination.tabs.iter().any(|t| t.id == drag.id)
            || destination
                .tabs
                .get(destination.active_tab_idx)
                .is_some_and(|tab| {
                    !destination
                        .terminal_split
                        .as_ref()
                        .is_some_and(|tree| tree.contains(&tab.id))
                })
        {
            return;
        }
        let active_id = self.tabs.get(self.active_tab_idx).map(|t| t.id.clone());
        let successor = self
            .terminal_split
            .as_ref()
            .and_then(|t| t.group(&drag.id))
            .and_then(|ids| {
                let at = ids.iter().position(|id| id == &drag.id)?;
                ids.get(at + 1)
                    .or_else(|| at.checked_sub(1).and_then(|n| ids.get(n)))
                    .cloned()
            });
        let moved = self.tabs.remove(idx);
        self.terminal_split = self
            .terminal_split
            .take()
            .and_then(|tree| tree.without(&drag.id));
        self.sender_panel
            .update(cx, |panel, pcx| panel.remove_tab(&drag.id, pcx));
        self.filer_remove_terminal_cwd(&drag.id, cx);
        let chosen = if active_id.as_deref() == Some(drag.id.as_str()) {
            successor
        } else {
            active_id
        };
        self.active_tab_idx = chosen
            .as_ref()
            .and_then(|id| self.tabs.iter().position(|t| &t.id == id))
            .unwrap_or_else(|| {
                let mut leaves = Vec::new();
                if let Some(tree) = &self.terminal_split {
                    tree.leaves(&mut leaves);
                }
                self.tabs
                    .iter()
                    .position(|t| leaves.contains(&t.id))
                    .unwrap_or(0)
            });
        if self.tabs.is_empty()
            || !self
                .terminal_split
                .as_ref()
                .is_some_and(|t| matches!(t, TerminalSplit::Branch { .. }))
        {
            self.split_zoomed = false;
        }
        if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            if let Some(tree) = &mut self.terminal_split {
                tree.select(&tab.id);
            }
            window.focus(&tab.primary_view.read(cx).focus_handle.clone(), cx);
        } else {
            window.focus(&self.focus_handle, cx);
        }
        self.cancel_shortcut_prefix();
        self.tmux_resize_repeat = None;
        self.notify_filer_tab_changed(cx);
        let target_state = self.windows[target]
            .state
            .as_mut()
            .expect("destination checked above");
        let anchor = target_state
            .tabs
            .get(target_state.active_tab_idx)
            .map(|t| t.id.clone());
        match (&mut target_state.terminal_split, anchor) {
            (Some(tree), Some(anchor)) => {
                tree.add_to_group(&anchor, moved.id.clone());
            }
            _ => target_state.terminal_split = Some(TerminalSplit::leaf(moved.id.clone())),
        }
        moved.primary_view.update(cx, |view, vcx| {
            view.set_theme(MetroTheme::for_mode(target_state.layout.theme_mode), vcx);
            view.set_font_size(target_state.layout.font_size_px, vcx);
            view.gutter_mode = target_state.layout.gutter_mode;
            view.highlight_keywords = target_state.layout.highlight_keywords;
            vcx.notify();
        });
        target_state.tabs.push(moved);
        target_state.active_tab_idx = target_state.tabs.len() - 1;
        self.status_message = i18n_args(
            "Tab moved to workspace {name}",
            &[("name", &self.windows[target].name)],
        );
        self.persist_workspaces(cx);
        cx.notify();
    }

    pub(in crate::shell) fn switch_window(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if idx >= self.windows.len() || idx == self.current_window {
            return;
        }
        if self.layout.focus_mode {
            self.exit_focus_mode(window, cx);
        }
        let Some(next) = self.windows[idx].state.take() else {
            return;
        };
        let old = self.take_workspace(cx);
        self.windows[self.current_window].state = Some(old);
        self.put_workspace(next, cx);
        self.current_window = idx;
        self.notify_filer_tab_changed(cx);
        self.active_input = ActiveTextInput::None;
        self.close_popovers();
        if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            let fh = tab.primary_view.read(cx).focus_handle.clone();
            window.focus(&fh, cx);
        }
        self.status_message = i18n_args(
            "{name} · {count} tabs",
            &[
                ("name", &self.windows[idx].name),
                ("count", &self.tabs.len().to_string()),
            ],
        );
        cx.notify();
    }

    pub(in crate::shell) fn new_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.layout.focus_mode {
            self.exit_focus_mode(window, cx);
        }
        if self.windows.len() >= 32 {
            self.status_message = i18n("Maximum of 32 windows reached.").to_owned();
            cx.notify();
            return;
        }
        let mut n = 1;
        while self.windows.iter().any(|w| w.name == format!("Window {n}")) {
            n += 1;
        }
        let old = self.take_workspace(cx);
        let theme = old.layout.theme_mode;
        self.windows[self.current_window].state = Some(old);
        self.windows.push(WorkWindow {
            name: format!("Window {n}"),
            state: None,
        });
        self.current_window = self.windows.len() - 1;
        self.layout.theme_mode = theme;
        self.layout.right_panel_visible = false;
        self.theme = MetroTheme::for_mode(theme);
        self.theme.metrics.ui_font_size = self.ui_font_size as f32;
        self.theme.metrics.ui_font_small = (self.ui_font_size as f32 * 11.0 / 12.0).round();
        self.active_input = ActiveTextInput::None;
        self.close_popovers();
        self.spawn_tab_from_profile(ConnectionProfile::local_default(), cx);
        if let Some(tab) = self.tabs.first() {
            let fh = tab.primary_view.read(cx).focus_handle.clone();
            window.focus(&fh, cx);
        }
        self.status_message = i18n_args(
            "{name} opened",
            &[("name", &self.windows[self.current_window].name)],
        );
        cx.notify();
    }

    pub(in crate::shell) fn ask_window_dialog(
        &mut self,
        dialog: WindowDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_popovers();
        if matches!(
            self.dialog_state.window_dialog,
            Some(WindowDialog::ReplaceExport)
        ) && !matches!(dialog, WindowDialog::ReplaceExport)
        {
            self.pending_export = None;
            self.save_in_progress = false;
        }
        if matches!(
            dialog,
            WindowDialog::Close(_) | WindowDialog::CloseTabs | WindowDialog::Exit
        ) {
            self.dialog_state.confirmation_saved_input = self.active_input;
        }
        let name = match dialog {
            WindowDialog::Rename(idx) => self.windows.get(idx).map(|item| item.name.clone()),
            WindowDialog::RenameTab(idx) => self.tabs.get(idx).map(|tab| tab.title.clone()),
            WindowDialog::Close(_)
            | WindowDialog::CloseTabs
            | WindowDialog::SignalProcess
            | WindowDialog::Exit
            | WindowDialog::ReplaceExport => None,
        };
        if let Some(name) = name {
            self.window_name_draft = name;
            self.active_input = ActiveTextInput::WindowName;
            self.edit_field = ActiveTextInput::None;
            self.init_edit_selection(&*cx);
            self.edit_anchor = 0;
            self.reset_caret();
        } else {
            self.active_input = ActiveTextInput::None;
        }
        self.dialog_state.window_dialog = Some(dialog);
        self.dialog_state.confirmation_generation =
            self.dialog_state.confirmation_generation.wrapping_add(1);
        self.dialog_state.native_confirmation_open = false;
        if matches!(
            dialog,
            WindowDialog::Close(_) | WindowDialog::CloseTabs | WindowDialog::Exit
        ) {
            self.open_native_confirmation(dialog, window, cx);
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(in crate::shell) fn request_close_tabs(
        &mut self,
        ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<_> = ids
            .into_iter()
            .filter(|id| self.tabs.iter().any(|tab| &tab.id == id))
            .collect();
        if ids.is_empty() {
            return;
        }
        self.pending_close_tabs = ids;
        self.pending_close_workspace = self.current_window;
        self.ask_window_dialog(WindowDialog::CloseTabs, window, cx);
    }

    pub(in crate::shell) fn cancel_window_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.monitor_panel
            .update(cx, |panel, pcx| panel.clear_pending_signal(pcx));
        self.dialog_state.native_confirmation_open = false;
        self.dialog_state.confirmation_window = None;
        self.dialog_state.confirmation_generation =
            self.dialog_state.confirmation_generation.wrapping_add(1);
        if matches!(
            self.dialog_state.window_dialog.take(),
            Some(WindowDialog::ReplaceExport)
        ) {
            self.pending_export = None;
            self.save_in_progress = false;
            self.status_message = i18n("Save cancelled.").to_owned();
        }
        self.active_input = ActiveTextInput::None;
        if self.lock_state.lock_view.is_some() {
            self.active_input = match self.lock_state.lock_view {
                Some(LockView::Setup) if self.lock_state.lock_settings.has_password() => {
                    ActiveTextInput::LockCurrent
                }
                Some(LockView::Setup) => ActiveTextInput::LockPassword,
                Some(LockView::Locked) if self.lock_state.lock_settings.has_password() => {
                    ActiveTextInput::LockPassword
                }
                _ => ActiveTextInput::None,
            };
            window.focus(&self.focus_handle, cx);
        } else if self.ssh_password_prompt.is_some() {
            self.active_input = ActiveTextInput::SshPassword;
            self.reset_caret();
            window.focus(&self.focus_handle, cx);
        } else if self.ssh_prompt.is_some() {
            window.focus(&self.focus_handle, cx);
        } else if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            let focus = tab.primary_view.read(cx).focus_handle.clone();
            window.focus(&focus, cx);
        }
        if self.dialog_state.dialog_window.is_some() {
            self.active_input = self.dialog_state.confirmation_saved_input;
            self.reset_caret();
            self.activate_top_dialog(cx);
        }
        cx.notify();
    }

    pub(in crate::shell) fn submit_window_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.dialog_state.window_dialog.take() else {
            return;
        };
        self.dialog_state.native_confirmation_open = false;
        self.dialog_state.confirmation_window = None;
        self.dialog_state.confirmation_generation =
            self.dialog_state.confirmation_generation.wrapping_add(1);
        self.active_input = ActiveTextInput::None;
        match dialog {
            WindowDialog::Rename(idx) => {
                if let Some(item) = self.windows.get_mut(idx) {
                    let name: String = self.window_name_draft.trim().chars().take(40).collect();
                    item.name = if name.is_empty() {
                        format!("Window {}", idx + 1)
                    } else {
                        name
                    };
                    self.status_message =
                        i18n_args("Window renamed to {name}", &[("name", &item.name)]);
                }
            }
            WindowDialog::RenameTab(idx) => {
                let name: String = self.window_name_draft.trim().chars().take(80).collect();
                if let Some(tab) = self.tabs.get_mut(idx) {
                    let name = if name.is_empty() {
                        tab.default_title.clone()
                    } else {
                        name
                    };
                    tab.title = name.clone();
                    tab.primary_view
                        .update(cx, |view, _| view.title = name.clone());
                    self.status_message = i18n_args("Tab renamed to {title}", &[("title", &name)]);
                }
            }
            WindowDialog::ReplaceExport => {
                if let Some(pending) = self.pending_export.take() {
                    let save_epoch = self.save_epoch.clone();
                    let generation = save_epoch.load(std::sync::atomic::Ordering::Acquire);
                    cx.spawn(async move |weak, cx| {
                        let result = cx
                            .background_executor()
                            .spawn(async move {
                                if save_epoch.load(std::sync::atomic::Ordering::Acquire)
                                    != generation
                                {
                                    return Err(std::io::Error::other("Save cancelled."));
                                }
                                replace_export(
                                    &pending.path,
                                    pending.content.as_bytes(),
                                    &pending.expected,
                                )
                                .map(|()| (pending.path, pending.kind))
                            })
                            .await;
                        let _ = weak.update(cx, |this, cx| {
                            if this.save_epoch.load(std::sync::atomic::Ordering::Acquire)
                                != generation
                            {
                                return;
                            }
                            this.save_in_progress = false;
                            this.status_message = export_result_message(result);
                            cx.notify();
                        });
                    })
                    .detach();
                } else {
                    self.save_in_progress = false;
                }
            }
            WindowDialog::CloseTabs => {
                let ids = std::mem::take(&mut self.pending_close_tabs);
                if self.current_window == self.pending_close_workspace {
                    for id in ids {
                        if let Some(idx) = self.tabs.iter().position(|tab| tab.id == id) {
                            self.close_tab(idx, cx);
                        }
                    }
                }
            }
            WindowDialog::SignalProcess => {
                self.confirm_monitor_signal(cx);
                cx.notify();
            }
            WindowDialog::Exit => {
                self.capture_main_window_size(window);
                // 退出前必须同步落盘：异步 worker 可能在 `quit()` 后来不及执行。
                self.persist_workspaces_sync(cx);
                cx.quit();
                return;
            }
            WindowDialog::Close(idx) => {
                if self.windows.len() > 1 && idx < self.windows.len() {
                    if idx == self.current_window {
                        let next = if idx + 1 < self.windows.len() {
                            idx + 1
                        } else {
                            idx - 1
                        };
                        self.switch_window(next, window, cx);
                    }
                    let removed = self.windows.remove(idx);
                    if let Some(state) = removed.state {
                        for tab in state.tabs {
                            tab.primary_view.read(cx).session.shutdown();
                        }
                    }
                    if idx < self.current_window {
                        self.current_window -= 1;
                    }
                    self.status_message = i18n_args("{name} closed", &[("name", &removed.name)]);
                }
            }
        }
        if self.dialog_state.dialog_window.is_some() {
            self.active_input = self.dialog_state.confirmation_saved_input;
            self.reset_caret();
            self.activate_top_dialog(cx);
        } else if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            let fh = tab.primary_view.read(cx).focus_handle.clone();
            window.focus(&fh, cx);
        }
        cx.notify();
    }

    pub(in crate::shell) fn move_window(
        &mut self,
        idx: usize,
        delta: isize,
        cx: &mut Context<Self>,
    ) {
        let target = idx.checked_add_signed(delta);
        if let Some(target) = target.filter(|n| *n < self.windows.len()) {
            self.windows.swap(idx, target);
            if self.current_window == idx {
                self.current_window = target;
            } else if self.current_window == target {
                self.current_window = idx;
            }
        }
        cx.notify();
    }

    pub fn spawn_tab_from_profile(&mut self, profile: ConnectionProfile, cx: &mut Context<Self>) {
        self.spawn_tab_from_profile_with_password(profile, None, cx);
    }

    /// Opens a tab, optionally pre-answering the first SSH password prompt with a
    /// value typed in the connection form. The secret lives only in the worker.
    pub fn spawn_tab_from_profile_with_password(
        &mut self,
        profile: ConnectionProfile,
        initial_password: Option<Zeroizing<String>>,
        cx: &mut Context<Self>,
    ) {
        self.spawn_tab_from_profile_with_credentials(profile, initial_password, Vec::new(), cx);
    }

    /// Like [`Self::spawn_tab_from_profile_with_password`], but also passes
    /// per-hop passwords typed for custom jump hosts. They answer each hop's
    /// first password attempt and are never written to the profile.
    pub fn spawn_tab_from_profile_with_credentials(
        &mut self,
        profile: ConnectionProfile,
        initial_password: Option<Zeroizing<String>>,
        jump_passwords: Vec<term_core::SshJumpPassword>,
        cx: &mut Context<Self>,
    ) {
        let tab_id = format!("tab-{}", self.next_tab_seq);
        self.next_tab_seq += 1;
        let base = profile.name.clone();
        let title = if self.tabs.iter().all(|t| t.title != base) {
            base
        } else {
            (2..)
                .map(|n| format!("{base} ({n})"))
                .find(|candidate| self.tabs.iter().all(|t| t.title != *candidate))
                .expect("available tab title")
        };
        let init_grid = TerminalGridSize {
            cols: 120,
            rows: 34,
            cell_width_px: 8,
            cell_height_px: 19,
        };
        let mut effective_profile = profile.clone();
        if effective_profile.use_global_proxy
            && matches!(
                effective_profile.transport,
                TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp
            )
        {
            if self.proxy_state.global_proxy == ProxySpec::None {
                self.status_message =
                    i18n("Global proxy is not configured; no connection was made.").to_owned();
                cx.notify();
                return;
            }
            effective_profile.proxy = self.proxy_state.global_proxy.clone();
            effective_profile.proxy_username = self.proxy_state.global_proxy_username.clone();
            effective_profile.global_proxy_credential_id =
                self.proxy_state.global_proxy_credential_id.clone();
        }
        match TerminalSessionHandle::spawn_with_credentials(
            tab_id.clone(),
            effective_profile,
            init_grid,
            self.effective_terminal_scheme(),
            self.spawn_real_pty,
            self.scrollback_lines as usize,
            initial_password,
            jump_passwords,
        ) {
            Ok(handle) => {
                let theme = self.themed(self.theme.clone());
                let font_size = self.layout.font_size_px;
                let font_ligatures = self.font_ligatures;
                let font_override = self.terminal_font.clone().map(SharedString::from);
                let render_bold = self.bold_text;
                let cursor_override = self.cursor_shape_setting();
                let cursor_blink = self.cursor_blink;
                let background_opacity = self.background_opacity;
                let gutter = self.layout.gutter_mode;
                let highlight_keywords = self.layout.highlight_keywords;
                let view_title = title.clone();
                let view_id = tab_id.clone();
                let weak_workbench = cx.weak_entity();
                let primary_view = cx.new(|vcx| {
                    let mut v = TerminalView::new(
                        view_id, view_title, handle, theme, font_size, gutter, vcx,
                    );
                    v.font_ligatures = font_ligatures;
                    v.highlight_keywords = highlight_keywords;
                    v.font_family_override = font_override;
                    v.render_bold = render_bold;
                    v.cursor_style_override = cursor_override;
                    v.set_cursor_blink(cursor_blink, vcx);
                    v.set_background_opacity(background_opacity, vcx);
                    let weak_focus = weak_workbench.clone();
                    v.workspace_focus_handler = Some(Rc::new(move |id, cx| {
                        let _ = weak_focus.update(cx, |workbench, cx| {
                            if let Some(idx) = workbench.tabs.iter().position(|t| t.id == id) {
                                if workbench.active_tab_idx != idx {
                                    workbench.cancel_shortcut_prefix();
                                }
                                workbench.active_tab_idx = idx;
                                workbench.notify_filer_tab_changed(cx);
                                cx.notify();
                            }
                        });
                    }));
                    let weak_status = weak_workbench.clone();
                    v.workspace_status_handler = Some(Rc::new(move |message, cx| {
                        let _ = weak_status.update(cx, |wb, cx| {
                            if wb.lock_state.lock_view.is_none() {
                                wb.status_message = message.to_owned();
                                cx.notify();
                            }
                        });
                    }));
                    let weak_context = weak_workbench.clone();
                    v.workspace_context_handler = Some(Rc::new(move |id, position, window, cx| {
                        // The terminal entity is currently borrowed for the mouse event;
                        // defer opening so popup rendering can safely inspect that entity.
                        let id = id.to_owned();
                        let parent = window.window_handle().downcast::<Workbench>();
                        let weak_context = weak_context.clone();
                        cx.defer(move |cx| {
                            let _ = weak_context.update(cx, |wb, cx| {
                                if wb.lock_state.lock_view.is_some() {
                                    return;
                                }
                                let Some(idx) = wb.tabs.iter().position(|tab| tab.id == id) else {
                                    return;
                                };
                                wb.activate_terminal_tab(idx, cx);
                                wb.close_popovers();
                                wb.terminal_context_target = Some(id);
                                wb.terminal_context_pos =
                                    (position.x / px(1.0), position.y / px(1.0));
                                wb.active_popover = Some(FloatingPopover::TerminalTextContext);
                                wb.bump_menu_anim();
                                let generation = wb.menu_state.menu_anim_seq;
                                if let Some(parent) = parent {
                                    cx.defer(move |app| {
                                        let _ = parent.update(app, |wb, window, cx| {
                                            if wb.active_popover
                                                == Some(FloatingPopover::TerminalTextContext)
                                                && wb.menu_state.menu_anim_seq == generation
                                            {
                                                wb.show_workbench_popup(
                                                    FloatingPopover::TerminalTextContext,
                                                    window,
                                                    cx,
                                                );
                                                cx.notify();
                                            }
                                        });
                                    });
                                }
                                cx.notify();
                            });
                        });
                    }));
                    v.workspace_key_handler = Some(Rc::new(move |key, window, cx| {
                        weak_workbench
                            .update(cx, |workbench, cx| {
                                workbench.handle_workspace_key(key, window, cx, true)
                            })
                            .unwrap_or(false)
                    }));
                    v
                });
                let old_active = self.tabs.get(self.active_tab_idx).map(|t| t.id.clone());
                if let Some(tree) = &mut self.terminal_split {
                    if let Some(old) = old_active {
                        tree.add_to_group(&old, tab_id.clone());
                    }
                } else {
                    self.terminal_split = Some(TerminalSplit::leaf(tab_id.clone()));
                }
                let profile_id = profile.id.clone();
                let explorer_panel = self.explorer_panel.clone();
                cx.defer(move |cx| {
                    explorer_panel.update(cx, |panel, pcx| {
                        if panel.tree().profiles.iter().any(|p| p.id == profile_id) {
                            panel.note_opened_profile(&profile_id, pcx);
                        }
                    });
                });
                self.tabs.push(TerminalTabEntry {
                    id: tab_id,
                    title: title.clone(),
                    default_title: title.clone(),
                    profile,
                    primary_view,
                });
                self.active_tab_idx = self.tabs.len() - 1;
                self.notify_filer_tab_changed(cx);
                if let Err(err) = self
                    .logger
                    .record(LogLevel::Info, "session", "Session started")
                {
                    self.log_error =
                        i18n_args("Log write failed: {err}", &[("err", &err.to_string())]);
                }
                self.status_message = i18n_args("Opened tab {title}", &[("title", &title)]);
                cx.notify();
            }
            Err(err) => {
                if let Err(log_err) =
                    self.logger
                        .record(LogLevel::Error, "session", "Failed to start session")
                {
                    self.log_error =
                        i18n_args("Log write failed: {err}", &[("err", &log_err.to_string())]);
                }
                self.status_message = i18n_args(
                    "Failed to start session: {err}",
                    &[("err", &err.to_string())],
                );
                cx.notify();
            }
        }
    }

    pub(in crate::shell) fn reconnect_active_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            tab.primary_view.read(cx).session.reconnect();
            self.status_message =
                i18n_args("Reconnect requested for {title}", &[("title", &tab.title)]);
            cx.notify();
        }
    }

    pub fn close_tab(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.tabs.len() {
            return;
        }
        let was_active = idx == self.active_tab_idx;
        let removed_id = self.tabs[idx].id.clone();
        let next_in_group = self
            .terminal_split
            .as_ref()
            .and_then(|tree| tree.group(&removed_id))
            .and_then(|ids| {
                let pos = ids.iter().position(|id| id == &removed_id)?;
                ids.get(pos + 1)
                    .or_else(|| pos.checked_sub(1).and_then(|i| ids.get(i)))
                    .cloned()
            });
        let removed = self.tabs.remove(idx);
        if let Some(tree) = self.terminal_split.take() {
            self.terminal_split = tree.without(&removed.id);
        }
        if idx < self.active_tab_idx {
            self.active_tab_idx -= 1;
        }
        self.filer_remove_terminal_cwd(&removed.id, cx);
        removed.primary_view.read(cx).session.shutdown();
        self.discard_stale_ssh_prompts();
        if self.tabs.is_empty() {
            self.active_tab_idx = 0;
            self.split_zoomed = false;
        } else if self.active_tab_idx >= self.tabs.len() {
            self.active_tab_idx = self.tabs.len() - 1;
        }
        self.notify_filer_tab_changed(cx);
        if self.terminal_split.is_none() {
            self.terminal_split = self
                .tabs
                .get(self.active_tab_idx)
                .map(|t| TerminalSplit::leaf(t.id.clone()));
        } else if was_active {
            let mut leaves = Vec::new();
            if let Some(tree) = &self.terminal_split {
                tree.leaves(&mut leaves);
            }
            if let Some(index) = next_in_group
                .as_ref()
                .and_then(|id| self.tabs.iter().position(|t| &t.id == id))
                .or_else(|| self.tabs.iter().position(|t| leaves.contains(&t.id)))
            {
                self.active_tab_idx = index;
                self.notify_filer_tab_changed(cx);
            }
        }
        if let Err(err) = self
            .logger
            .record(LogLevel::Info, "session", "Session closed")
        {
            self.log_error = i18n_args("Log write failed: {err}", &[("err", &err.to_string())]);
        }
        self.status_message = i18n_args("Closed tab {title}", &[("title", &removed.title)]);
        cx.notify();
    }

    pub(in crate::shell) fn set_profile_on_open_tabs(
        &mut self,
        profile: &ConnectionProfile,
        old_name: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let update = |tab: &mut TerminalTabEntry, cx: &mut Context<Self>| {
            if tab.profile.id == profile.id {
                if old_name.is_some_and(|name| tab.title == name) {
                    tab.title = profile.name.clone();
                }
                tab.profile.sync_display_metadata_from(profile);
                let title = tab.title.clone();
                tab.primary_view.update(cx, |view, _| view.title = title);
            }
        };
        for tab in &mut self.tabs {
            update(tab, cx);
        }
        for window in &mut self.windows {
            if let Some(state) = &mut window.state {
                for tab in &mut state.tabs {
                    update(tab, cx);
                }
            }
        }
    }

    pub fn toggle_active_favorite(&mut self, cx: &mut Context<Self>) {
        let id = self
            .tabs
            .get(self.active_tab_idx)
            .map(|t| t.profile.id.clone());
        if let Some(id) = id {
            self.toggle_profile_favorite(&id, cx);
        }
    }
}
