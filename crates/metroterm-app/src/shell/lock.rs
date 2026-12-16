//! In-window lock UI. Terminal workers continue running but are not rendered or focused.
use super::*;

/// X11 ScreenSaver idle counter covers real keyboard and mouse activity, not PTY output.
#[cfg(target_os = "linux")]
pub(in crate::shell) fn system_idle_millis() -> Option<u32> {
    use x11rb::connection::Connection;
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    x11rb::protocol::screensaver::query_info(&conn, root)
        .ok()?
        .reply()
        .ok()
        .map(|r| r.ms_since_user_input)
}
#[cfg(not(target_os = "linux"))]
pub(in crate::shell) fn system_idle_millis() -> Option<u32> {
    None
}

impl Workbench {
    fn focus_lock_field(
        &mut self,
        field: ActiveTextInput,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_input = field;
        self.edit_field = ActiveTextInput::None;
        self.ime_marked = None;
        self.input_caret_on = true;
        self.init_edit_selection();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }
    fn reset_transient_ui_state(&mut self, cx: &mut Context<Self>) {
        self.save_epoch
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        self.save_in_progress = false;
        self.cancel_sensitive_ssh_prompts();
        self.cancel_remote_batch();
        self.cancel_remote_transfer();
        self.close_popovers();
        while self.layout.active_modal.is_some() {
            self.close_modal_window(cx);
        }
        if matches!(self.window_dialog, Some(WindowDialog::ReplaceExport)) {
            self.pending_export = None;
            self.save_in_progress = false;
        }
        self.window_dialog = None;
        self.native_confirmation_open = false;
        self.confirmation_window = None;
        self.confirmation_generation = self.confirmation_generation.wrapping_add(1);
        self.pending_close_tabs.clear();
        self.pending_monitor_signal = None;
        self.explorer_dialog = None;
        self.filer_operation = None;
    }
    pub(in crate::shell) fn open_lock_setup(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mcp.revoke_pending_reads();
        self.reset_transient_ui_state(cx);
        self.lock_password.clear();
        self.lock_confirm.clear();
        self.lock_current.clear();
        self.lock_error.clear();
        self.lock_skip_prompt = self.lock_settings.skip_prompt;
        self.lock_view = Some(LockView::Setup);
        let first = if self.lock_settings.has_password() {
            ActiveTextInput::LockCurrent
        } else {
            ActiveTextInput::LockPassword
        };
        self.focus_lock_field(first, window, cx);
    }
    pub(in crate::shell) fn request_lock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_lock_impl(false, window, cx);
    }
    pub(in crate::shell) fn request_idle_lock(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_lock_impl(true, window, cx);
    }
    fn request_lock_impl(&mut self, idle: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.lock_view.is_some() {
            return;
        }
        self.reset_transient_ui_state(cx);
        if !idle && !self.lock_settings.has_password() && !self.lock_settings.skip_prompt {
            self.open_lock_setup(window, cx);
        } else {
            self.enter_lock(window, cx);
        }
    }
    fn enter_lock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut next = self.lock_settings.clone();
        next.locked = next.has_password();
        if next.has_password() {
            if let Err(err) = Self::save_lock_settings(&next) {
                self.lock_error = format!("保存锁屏状态失败：{err}");
                self.status_message = self.lock_error.clone();
                cx.notify();
                return;
            }
        }
        self.lock_settings = next;
        self.activate_lock(window, cx);
    }
    fn activate_lock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mcp.revoke_pending_reads();
        self.cancel_sensitive_ssh_prompts();
        self.proxy_test_password.zeroize();
        self.lock_view = Some(LockView::Locked);
        self.lock_password.clear();
        self.lock_confirm.clear();
        self.lock_current.clear();
        self.lock_error.clear();
        self.cancel_shortcut_prefix();
        self.tmux_resize_repeat = None;
        self.drag_target = None;
        self.focus_lock_field(
            if self.lock_settings.has_password() {
                ActiveTextInput::LockPassword
            } else {
                ActiveTextInput::None
            },
            window,
            cx,
        );
    }
    fn setup_and_lock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lock_password.is_empty() {
            self.lock_error = "请输入密码，或选择不设置密码直接锁屏".into();
            cx.notify();
            return;
        }
        if self.lock_password != self.lock_confirm {
            self.lock_error = "两次输入的密码不一致".into();
            cx.notify();
            return;
        }
        if self.lock_settings.has_password() && !self.lock_settings.verify(&self.lock_current) {
            self.lock_current.clear();
            self.lock_error = "当前密码错误".into();
            self.focus_lock_field(ActiveTextInput::LockCurrent, window, cx);
            return;
        }
        let mut next = self.lock_settings.clone();
        if let Err(e) = next.set_password(&self.lock_password) {
            self.lock_error = e.to_string();
            cx.notify();
            return;
        }
        next.skip_prompt = self.lock_skip_prompt;
        next.locked = true;
        if let Err(e) = Self::save_lock_settings(&next) {
            self.lock_error = format!("保存锁屏密码失败：{e}");
            cx.notify();
            return;
        }
        self.lock_settings = next;
        self.activate_lock(window, cx);
    }
    fn skip_and_lock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut next = self.lock_settings.clone();
        next.skip_prompt = self.lock_skip_prompt;
        if let Err(e) = Self::save_lock_settings(&next) {
            self.lock_error = format!("保存锁屏设置失败：{e}");
            cx.notify();
            return;
        }
        self.lock_settings = next;
        self.enter_lock(window, cx);
    }
    fn remove_lock_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.lock_settings.verify(&self.lock_current) {
            self.lock_current.clear();
            self.lock_error = "当前密码错误".into();
            self.focus_lock_field(ActiveTextInput::LockCurrent, window, cx);
            return;
        }
        let mut next = self.lock_settings.clone();
        next.password = None;
        next.locked = false;
        next.skip_prompt = self.lock_skip_prompt;
        if let Err(e) = Self::save_lock_settings(&next) {
            self.lock_error = format!("移除密码失败：{e}");
            cx.notify();
            return;
        }
        self.lock_settings = next;
        self.close_lock_setup(window, cx);
        self.status_message = "已移除锁屏密码".into();
    }
    fn close_lock_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.lock_view = None;
        self.lock_password.clear();
        self.lock_confirm.clear();
        self.lock_current.clear();
        self.lock_error.clear();
        self.active_input = ActiveTextInput::None;
        self.ime_marked = None;
        if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            let focus = tab.primary_view.read(cx).focus_handle.clone();
            window.focus(&focus, cx);
        }
        cx.notify();
    }
    fn unlock_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lock_broken {
            return;
        }
        if self.lock_settings.has_password() && !self.lock_settings.verify(&self.lock_password) {
            self.lock_password.clear();
            self.edit_field = ActiveTextInput::None;
            self.lock_error = "密码错误".into();
            self.focus_lock_field(ActiveTextInput::LockPassword, window, cx);
            return;
        }
        let mut next = self.lock_settings.clone();
        next.locked = false;
        if next.has_password() {
            if let Err(e) = Self::save_lock_settings(&next) {
                self.lock_password.clear();
                self.lock_error = format!("保存解锁状态失败：{e}");
                cx.notify();
                return;
            }
        }
        self.lock_settings = next;
        self.close_lock_setup(window, cx);
        if self.mcp.config.enabled && self.mcp.phase == mcp_control::Phase::Off {
            self.start_desktop_mcp_config(self.mcp.config.clone(), cx);
        }
        self.status_message = "已解锁".into();
    }
    fn lock_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let name = ev.keystroke.key.to_ascii_lowercase();
        if self.native_confirmation_open {
            cx.stop_propagation();
            return;
        }
        if matches!(self.window_dialog, Some(WindowDialog::Exit)) {
            match name.as_str() {
                "escape" => self.cancel_window_dialog(window, cx),
                "enter" | "return" => self.submit_window_dialog(window, cx),
                _ => {}
            }
            cx.stop_propagation();
            return;
        }
        match self.lock_view {
            Some(LockView::Setup) => match name.as_str() {
                "escape" => self.close_lock_setup(window, cx),
                "tab" => {
                    let next = match self.active_input {
                        ActiveTextInput::LockCurrent => ActiveTextInput::LockPassword,
                        ActiveTextInput::LockPassword => ActiveTextInput::LockConfirm,
                        _ if self.lock_settings.has_password() => ActiveTextInput::LockCurrent,
                        _ => ActiveTextInput::LockPassword,
                    };
                    self.focus_lock_field(next, window, cx);
                }
                "enter" | "return" => match self.active_input {
                    ActiveTextInput::LockCurrent => {
                        self.focus_lock_field(ActiveTextInput::LockPassword, window, cx)
                    }
                    ActiveTextInput::LockPassword => {
                        self.focus_lock_field(ActiveTextInput::LockConfirm, window, cx)
                    }
                    _ => self.setup_and_lock(window, cx),
                },
                _ => {
                    self.lock_error.clear();
                    self.edit_field_key(&ev.keystroke, cx);
                }
            },
            Some(LockView::Locked) => match name.as_str() {
                "enter" | "return" => self.unlock_screen(window, cx),
                _ if self.lock_settings.has_password() && !self.lock_broken => {
                    self.lock_error.clear();
                    self.edit_field_key(&ev.keystroke, cx);
                }
                _ => {}
            },
            None => {}
        }
        cx.stop_propagation();
    }
    pub(in crate::shell) fn lock_password_field(
        &self,
        id: &'static str,
        field: ActiveTextInput,
        hint: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let value = match field {
            ActiveTextInput::LockPassword => &self.lock_password,
            ActiveTextInput::LockConfirm => &self.lock_confirm,
            ActiveTextInput::SshPassword => &self.ssh_password,
            _ => &self.lock_current,
        };
        let focused = self.active_input == field;
        let (anchor, cursor) = self.edit_selection(field, value);
        let show_path = field == ActiveTextInput::SshPassword
            && self
                .ssh_password_prompt
                .as_ref()
                .is_some_and(|(_, _, prompt)| {
                    matches!(prompt.kind, SessionAuthPromptKind::PrivateKeyPath)
                });
        let to_mask = |i: usize| {
            if show_path {
                i
            } else {
                masked_offset(value, i)
            }
        };
        let selection =
            (anchor != cursor).then(|| (to_mask(anchor.min(cursor)), to_mask(anchor.max(cursor))));
        let mask = if show_path {
            value.to_string()
        } else {
            masked_text(value)
        };
        let index = match field {
            ActiveTextInput::LockCurrent => 0,
            ActiveTextInput::LockPassword => 1,
            _ => 2,
        };
        let visible = self.lock_field_visible[index];
        div()
            .id(id)
            .relative()
            .w_full()
            .h(px(METRO_COMPACT_FORM_HEIGHT))
            .px(px(METRO_INPUT_INSET))
            .bg(to_hsla(ui.control_bg))
            .border_1()
            .border_color(to_hsla(if focused {
                ui.control_focus
            } else {
                ui.control_line
            }))
            .flex()
            .items_center()
            .overflow_hidden()
            .cursor_text()
            .text_size(metroterm_ui::ui_text_size(12.0))
            .text_color(to_hsla(ui.ink))
            .when(focused, |el| {
                el.child(ime::anchor(cx.entity(), self.focus_handle.clone()))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.focus_lock_field(field, window, cx);
                    if ev.click_count >= 2 {
                        this.edit_anchor = 0;
                        this.edit_cursor = this.ime_text().map_or(0, str::len);
                        cx.notify();
                    }
                    cx.stop_propagation();
                }),
            )
            .child({
                // A private-key path prompt is not a secret, so it is shown in clear.
                let revealed = visible && !show_path;
                let content = if value.is_empty() && !focused {
                    div().text_color(to_hsla(ui.placeholder)).child(hint)
                } else if revealed {
                    render_form_text(
                        value.to_string(),
                        cursor,
                        (anchor != cursor).then(|| (anchor.min(cursor), anchor.max(cursor))),
                        focused && self.input_caret_on,
                        to_hsla(ui.ink),
                        to_hsla(ui.caret),
                        to_hsla(ui.control_focus),
                    )
                } else {
                    render_form_text(
                        mask,
                        to_mask(cursor),
                        selection,
                        focused && self.input_caret_on,
                        to_hsla(ui.ink),
                        to_hsla(ui.caret),
                        to_hsla(ui.control_focus),
                    )
                };
                let edit = if show_path || revealed {
                    self.interactive_edit_value(
                        field,
                        value.to_string(),
                        0,
                        content,
                        cx.entity(),
                        self.focus_handle.clone(),
                    )
                } else {
                    self.interactive_masked_value(
                        field,
                        value,
                        content,
                        cx.entity(),
                        self.focus_handle.clone(),
                    )
                };
                edit.flex_1().min_w_0()
            })
            .when(!show_path, |el| {
                el.child(
                    create_input_icon_slot()
                        .id(("lock-field-eye", index))
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, dcx| {
                            this.lock_field_visible[index] = !this.lock_field_visible[index];
                            dcx.notify();
                            dcx.stop_propagation();
                        }))
                        .child(create_icon(
                            if visible {
                                IconName::Eye
                            } else {
                                IconName::EyeOff
                            },
                            14.0,
                            to_hsla(if visible { ui.ink } else { ui.muted }),
                        )),
                )
            })
    }
    /// Use the same native-window frame, content inset, shadow and border as the
    /// workbench. Only the area below the titlebar is replaced by the lock UI;
    /// the underlying interactive workbench is not mounted while locked.
    pub(in crate::shell) fn render_lock_window(
        &self,
        view: LockView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let (left, right, top, bottom) = apply_shadow_margins(window, WINDOW_SHADOW_INSET);
        let content = div()
            .relative()
            .size_full()
            .font_family(Self::ui_font_family(window))
            .text_color(to_hsla(ui.ink))
            .text_size(px(self.theme.metrics.ui_font_size))
            .bg(to_hsla(ui.bg))
            .flex()
            .flex_col()
            .when(!self.native_decorations_active, |el| {
                el.child(self.render_window_chrome(window, cx))
            })
            .child(self.render_lock_screen(view, window, cx))
            .when(
                matches!(self.window_dialog, Some(WindowDialog::Exit))
                    && !self.native_confirmation_open,
                |el| el.child(self.render_window_dialog(WindowDialog::Exit, cx)),
            )
            .when(
                !self.native_decorations_active
                    && !window.is_maximized()
                    && !window.is_fullscreen(),
                |el| {
                    el.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .border_1()
                            .border_color(to_hsla(ui.window_border)),
                    )
                },
            );
        div()
            .size_full()
            .bg(gpui::transparent_black())
            .pl(px(left))
            .pr(px(right))
            .pt(px(top))
            .pb(px(bottom))
            .child(
                div()
                    .size_full()
                    .when(left + right + top + bottom > 0.0, |el| {
                        el.shadow(Self::window_shadows(ui))
                    })
                    .child(content),
            )
            // Resize handles sit on the window root so the transparent shadow
            // margin is part of the drag target, not just the panel edge.
            .children(self.render_client_window_resize_handles(window, false))
    }

    pub(in crate::shell) fn render_lock_screen(
        &self,
        view: LockView,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let protected = self.lock_settings.has_password();
        let now = chrono::Local::now();
        div().id("lock-screen-root").key_context("LockScreen").track_focus(&self.focus_handle)
            .font_family(Self::ui_font_family(window)).w_full().flex_1().min_h(px(0.0)).bg(to_hsla(ui.bg)).text_color(to_hsla(ui.ink))
            .flex().items_center().justify_center()
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.lock_key(ev, window, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                if view == LockView::Locked && !protected && !this.lock_broken { this.unlock_screen(window, cx); }
                else { window.focus(&this.focus_handle, cx); }
                cx.stop_propagation();
            }))
            .child(match view {
                LockView::Setup => dialogs::modal_card(ui, 480.0)
                    .child(create_dialog_embedded_titlebar(ui, tr("Preferences"), tr_legacy(if protected { "修改锁屏密码" } else { "设置锁屏密码" }),
                        div()))
                    .child(create_dialog_padded_content()
                        .child(create_form_hint(tr("A password is required to unlock if set. Without one, click to unlock. This is not an operating system lock."), ui))
                        .when(protected, |el| el.child(create_form_section().child(create_form_label(tr("CURRENT PASSWORD"), ui)).child(self.lock_password_field("lock-current-password", ActiveTextInput::LockCurrent, tr("CURRENT PASSWORD"), cx))))
                        .child(create_form_section().child(create_form_label(tr("NEW PASSWORD"), ui)).child(self.lock_password_field("lock-new-password", ActiveTextInput::LockPassword, tr("NEW PASSWORD"), cx)))
                        .child(create_form_section().child(create_form_label(tr("CONFIRM PASSWORD"), ui)).child(self.lock_password_field("lock-confirm-password", ActiveTextInput::LockConfirm, tr("CONFIRM PASSWORD"), cx)))
                        .child(create_checkbox("lock-skip-prompt", self.lock_skip_prompt, tr("Do not ask again"), ui).on_click(cx.listener(|this, _, _, cx| { this.lock_skip_prompt = !this.lock_skip_prompt; cx.notify(); })))
                        .when(!self.lock_error.is_empty(), |el| el.child(div().text_size(metroterm_ui::ui_text_size(12.0)).text_color(to_hsla(ui.status_connecting)).child(tr_legacy(&self.lock_error).to_owned()))))
                    .child(create_dialog_footer(ui)
                        .child(create_dialog_secondary_button("lock-cancel", ui).child(tr("Cancel")).on_click(cx.listener(|this, _, window, cx| this.close_lock_setup(window, cx))))
                        .when(!protected, |el| el.child(create_dialog_secondary_button("lock-skip", ui).child(tr("Skip and lock")).on_click(cx.listener(|this, _, window, cx| this.skip_and_lock(window, cx)))) )
                        .when(protected, |el| el.child(create_dialog_secondary_button("lock-remove", ui).child(tr("REMOVE PASSWORD")).on_click(cx.listener(|this, _, window, cx| this.remove_lock_password(window, cx)))) )
                        .child(create_dialog_primary_button("lock-set", ui).child(tr("Set and lock")).on_click(cx.listener(|this, _, window, cx| this.setup_and_lock(window, cx)))))
                    .into_any_element(),
                LockView::Locked => div().w(px(340.0)).max_w_full().flex().flex_col().items_center()
                    .child(div().size(px(56.0)).border_1().border_color(to_hsla(ui.line)).flex().items_center().justify_center().child(create_icon(IconName::Lock, 28.0, to_hsla(ui.muted))))
                    .child(div().mt(px(18.0)).text_size(px(64.0)).line_height(px(72.0)).child(now.format("%H:%M").to_string()))
                    .child(div().mt(px(10.0)).text_size(metroterm_ui::ui_text_size(13.0)).text_color(to_hsla(ui.muted)).child(now.format(if self.language == Language::English { "%B %d, %Y %A" } else { "%Y年%m月%d日 %A" }).to_string()))
                    .child(div().mt(px(30.0)).mb(px(14.0)).text_size(metroterm_ui::ui_text_size(12.0)).text_color(to_hsla(ui.muted)).child(tr("MetroTerm is locked")))
                    .when(protected && !self.lock_broken, |el| el.child(self.lock_password_field("lock-unlock-password", ActiveTextInput::LockPassword, tr("Lock password"), cx)))
                    .when(!self.lock_broken, |el| el.child(create_dialog_primary_button("lock-unlock", ui).mt(px(10.0)).child(tr("UNLOCK")).on_click(cx.listener(|this, _, window, cx| this.unlock_screen(window, cx)))))
                    .child(div().mt(px(10.0)).text_size(metroterm_ui::ui_text_size(12.0)).text_color(to_hsla(ui.status_connecting)).child(tr_legacy(&self.lock_error).to_owned()))
                    .when(!protected && !self.lock_broken, |el| el.child(div().mt(px(14.0)).text_size(metroterm_ui::ui_text_size(11.0)).text_color(to_hsla(ui.muted)).child(tr("No password set. Click anywhere or press Enter to unlock."))))
                    .into_any_element(),
            })
    }
}

impl MetroDialogWindow {
    pub(in crate::shell) fn open_settings_lock_setup(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_lock_setup = true;
        self.settings_lock_visible = [false; 3];
        self.settings_lock_error.clear();
        self.workbench.update(cx, |wb, wcx| {
            wb.commit_number_edit(wcx);
            wb.lock_password.zeroize();
            wb.lock_confirm.zeroize();
            wb.lock_current.zeroize();
            wb.active_input = if wb.lock_settings.has_password() {
                ActiveTextInput::LockCurrent
            } else {
                ActiveTextInput::LockPassword
            };
            wb.edit_field = ActiveTextInput::None;
            wb.input_caret_on = true;
            wcx.notify();
        });
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(in crate::shell) fn close_settings_lock_setup(&mut self, cx: &mut Context<Self>) {
        self.settings_lock_setup = false;
        self.settings_lock_visible = [false; 3];
        self.settings_lock_error.clear();
        self.workbench.update(cx, |wb, wcx| {
            wb.lock_password.zeroize();
            wb.lock_confirm.zeroize();
            wb.lock_current.zeroize();
            wb.active_input = ActiveTextInput::None;
            wb.edit_field = ActiveTextInput::None;
            wcx.notify();
        });
        cx.notify();
    }

    pub(in crate::shell) fn save_settings_lock_password(
        &mut self,
        remove: bool,
        cx: &mut Context<Self>,
    ) {
        let result = self.workbench.update(cx, |wb, wcx| -> Result<(), String> {
            if wb.lock_settings.has_password() && !wb.lock_settings.verify(&wb.lock_current) {
                return Err(tr("Current password is incorrect.").to_owned());
            }
            let mut lock = wb.lock_settings.clone();
            if remove {
                lock.password = None;
                lock.locked = false;
            } else {
                if wb.lock_password.is_empty() {
                    return Err(tr("Enter a new password.").to_owned());
                }
                if wb.lock_password != wb.lock_confirm {
                    return Err(tr("Passwords do not match.").to_owned());
                }
                lock.set_password(&wb.lock_password)
                    .map_err(|e| e.to_string())?;
            }
            Workbench::save_lock_settings(&lock)?;
            wb.lock_settings = lock;
            wcx.notify();
            Ok(())
        });
        match result {
            Ok(()) => self.close_settings_lock_setup(cx),
            Err(error) => {
                self.settings_lock_error = error;
                cx.notify();
            }
        }
    }

    fn settings_lock_field(
        &self,
        id: &'static str,
        field: ActiveTextInput,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let wb = self.workbench.read(cx);
        let value = match field {
            ActiveTextInput::LockCurrent => &wb.lock_current,
            ActiveTextInput::LockPassword => &wb.lock_password,
            _ => &wb.lock_confirm,
        };
        let focused = wb.active_input == field;
        let (anchor, cursor) = wb.edit_selection(field, value);
        let index = match field {
            ActiveTextInput::LockCurrent => 0,
            ActiveTextInput::LockPassword => 1,
            _ => 2,
        };
        let visible = self.settings_lock_visible[index];
        let selected = (anchor != cursor).then(|| {
            if visible {
                (anchor.min(cursor), anchor.max(cursor))
            } else {
                (
                    masked_offset(value, anchor.min(cursor)),
                    masked_offset(value, anchor.max(cursor)),
                )
            }
        });
        let display = if visible {
            value.to_owned()
        } else {
            masked_text(value)
        };
        let content = render_form_text(
            display,
            if visible {
                cursor
            } else {
                masked_offset(value, cursor)
            },
            selected,
            focused && wb.input_caret_on,
            to_hsla(ui.ink),
            to_hsla(ui.caret),
            to_hsla(ui.control_focus),
        );
        let edit = if visible {
            wb.interactive_edit_value(
                field,
                value.to_owned(),
                0,
                content,
                self.workbench.clone(),
                self.focus_handle.clone(),
            )
        } else {
            wb.interactive_masked_value(
                field,
                value,
                content,
                self.workbench.clone(),
                self.focus_handle.clone(),
            )
        };
        create_form_field(
            div()
                .id(id)
                .relative()
                .w_full()
                .h(px(PREFERENCES_CONTROL_HEIGHT))
                .px(px(METRO_INPUT_INSET)),
            ui,
            focused,
        )
        .when(focused, |el| {
            el.child(ime::anchor(cx.entity(), self.focus_handle.clone()))
        })
        .flex()
        .items_center()
        .overflow_hidden()
        .cursor_text()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, dcx| {
                window.focus(&this.focus_handle, dcx);
                this.workbench.update(dcx, |wb, wcx| {
                    wb.active_input = field;
                    wb.edit_field = ActiveTextInput::None;
                    wb.input_caret_on = true;
                    wcx.notify();
                });
                dcx.stop_propagation();
            }),
        )
        .child(edit)
        .child(
            create_input_icon_slot()
                .id(("settings-lock-visible", index))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, dcx| {
                        this.settings_lock_visible[index] = !this.settings_lock_visible[index];
                        dcx.notify();
                        dcx.stop_propagation();
                    }),
                )
                .child(create_icon(
                    if visible {
                        IconName::Eye
                    } else {
                        IconName::EyeOff
                    },
                    14.0,
                    to_hsla(if visible { ui.ink } else { ui.muted }),
                )),
        )
    }

    pub(in crate::shell) fn render_settings_lock_overlay(
        &self,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let has_password = self.workbench.read(cx).lock_settings.has_password();
        div()
            .id("settings-lock-overlay")
            .absolute()
            .inset_0()
            .bg(gpui::black().opacity(0.75))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, dcx| dcx.stop_propagation()),
            )
            .child(
                div()
                    .w_full()
                    .mx(px(6.0))
                    .bg(to_hsla(ui.menu_bg))
                    .border_1()
                    .border_color(to_hsla(ui.window_border))
                    .flex()
                    .flex_col()
                    .child(create_dialog_embedded_titlebar(
                        ui,
                        tr("Lock screen"),
                        tr(if has_password {
                            "Change lock password"
                        } else {
                            "Set lock password"
                        }),
                        div(),
                    ))
                    .child(
                        create_dialog_padded_content()
                            .when(has_password, |el| {
                                el.child(
                                    create_form_section()
                                        .child(create_form_label(tr("Current password"), ui))
                                        .child(self.settings_lock_field(
                                            "settings-lock-current",
                                            ActiveTextInput::LockCurrent,
                                            ui,
                                            cx,
                                        )),
                                )
                            })
                            .child(
                                create_form_section()
                                    .child(create_form_label(tr("New password"), ui))
                                    .child(self.settings_lock_field(
                                        "settings-lock-new",
                                        ActiveTextInput::LockPassword,
                                        ui,
                                        cx,
                                    )),
                            )
                            .child(
                                create_form_section()
                                    .child(create_form_label(tr("Confirm password"), ui))
                                    .child(self.settings_lock_field(
                                        "settings-lock-confirm",
                                        ActiveTextInput::LockConfirm,
                                        ui,
                                        cx,
                                    )),
                            )
                            .when(!self.settings_lock_error.is_empty(), |el| {
                                el.child(create_form_hint(self.settings_lock_error.clone(), ui))
                            }),
                    )
                    .child(
                        create_dialog_footer(ui)
                            .child(
                                create_dialog_secondary_button("settings-lock-cancel", ui)
                                    .child(tr("Cancel"))
                                    .on_click(cx.listener(|this, _, _, dcx| {
                                        this.close_settings_lock_setup(dcx)
                                    })),
                            )
                            .when(has_password, |el| {
                                el.child(
                                    create_dialog_secondary_button("settings-lock-remove", ui)
                                        .child(tr("Remove password"))
                                        .on_click(cx.listener(|this, _, _, dcx| {
                                            this.save_settings_lock_password(true, dcx)
                                        })),
                                )
                            })
                            .child(
                                create_dialog_primary_button("settings-lock-save", ui)
                                    .child(tr("Save"))
                                    .on_click(cx.listener(|this, _, _, dcx| {
                                        this.save_settings_lock_password(false, dcx)
                                    })),
                            ),
                    ),
            )
    }
}
