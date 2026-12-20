use super::*;
#[cfg(test)]
use crate::shell::settings::settings_button_probe;

/// Next highlight index for a select menu's arrow/home/end navigation.
/// `last` is the highest valid index; an empty menu returns 0.
fn select_highlight_next(highlight: usize, key: &str, last: usize) -> usize {
    match key {
        "up" => highlight.saturating_sub(1),
        "down" => (highlight + 1).min(last),
        "home" => 0,
        _ => last,
    }
}

struct PaletteCommand {
    title: String,
    keywords: String,
    shortcut: String,
    code: u16,
    disabled: bool,
}

impl MetroDialogWindow {
    fn palette_commands(wb: &Workbench) -> Vec<PaletteCommand> {
        let mut commands = Vec::new();
        let submenu_name = |sub| match sub {
            SubMenuId::Recent => "Recent",
            SubMenuId::Log => "Log",
            SubMenuId::Preferences => "Preferences",
            SubMenuId::Zoom => "Zoom",
        };
        for menu in TopMenu::ALL {
            for row in wb.build_top_menu_rows(menu) {
                let TopMenuRow::Item { code, label, shortcut, submenu, disabled, .. } = row else { continue; };
                if let Some(submenu) = submenu {
                    for child in wb.build_submenu_rows(submenu) {
                        if let TopMenuRow::Item { code, label, shortcut, disabled, .. } = child {
                            commands.push(PaletteCommand {
                                title: format!("{} / {} / {}", menu.label_en(), submenu_name(submenu), label),
                                keywords: format!("{} {} {} {} {}", menu.label_en(), submenu_name(submenu), label, tr_legacy(&label), shortcut),
                                shortcut: shortcut.to_owned(), code, disabled,
                            });
                        }
                    }
                } else {
                    commands.push(PaletteCommand {
                        title: format!("{} / {}", menu.label_en(), label),
                        keywords: format!("{} {} {} {}", menu.label_en(), label, tr_legacy(&label), shortcut),
                        shortcut: shortcut.to_owned(), code, disabled,
                    });
                }
            }
        }
        commands
    }

    fn run_palette_command(&mut self, code: u16, window: &mut Window, cx: &mut Context<Self>) {
        let main = self.workbench.read(cx).main_window_handle;
        self.close_self(window, cx);
        if let Some(main) = main {
            cx.defer(move |app| {
                let _ = main.update(app, |wb, window, cx| wb.execute_top_menu_code(code, window, cx));
            });
        }
    }

    // On Linux, honor the decoration mode actually granted by the window manager,
    // not just the preference: server decorations already provide the frame.
    pub(in crate::shell) fn uses_custom_chrome(decorations: Decorations) -> bool {
        !cfg!(target_os = "linux") || !matches!(decorations, Decorations::Server)
    }

    pub fn new(workbench: Entity<Workbench>, modal: ActiveModal, cx: &mut Context<Self>) -> Self {
        cx.observe(&workbench, |_, _, dcx| dcx.notify()).detach();
        let (session_local_shell, session_remote_host) = {
            let wb = workbench.read(cx);
            if wb.draft_transport == TransportKind::Local {
                (wb.draft_session_host.clone(), String::new())
            } else {
                (wb.default_shell.clone(), wb.draft_session_host.clone())
            }
        };
        let focus_draft = workbench.read(cx).focus_options.clone();
        Self {
            workbench,
            focus_draft,
            #[cfg(test)]
            focus_probes: Rc::new(RefCell::new(HashMap::new())),
            modal,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            snippet_add_open: false,
            hovered_stepper: None,
            log_folder_choosing: false,
            session_popup: None,
            session_shell_bounds: Rc::new(Cell::new(None)),
            session_term_bounds: Rc::new(Cell::new(None)),
            session_folder_bounds: Rc::new(Cell::new(None)),
            session_local_shell,
            session_remote_host,
            serial_scanning: false,
            serial_devices: Vec::new(),
            serial_scan_message: String::new(),
            proxy_testing: false,
            proxy_test_message: String::new(),
            proxy_test_cancel: None,
            proxy_password_visible: false,
            folder_picker_folded: HashSet::new(),
            folder_picker_highlight: None,
            folder_picker_scroll: ScrollHandle::new(),
            log_select_bounds: Rc::new(Cell::new(None)),
            font_select_bounds: Rc::new(Cell::new(None)),
            ui_font_select_bounds: Rc::new(Cell::new(None)),
            font_picker_fonts: Vec::new(),
            scheme_error: None,
            scheme_preview: None,
            #[cfg(test)]
            preferences_cancel_bounds: Rc::new(Cell::new(None)),
            #[cfg(test)]
            preferences_save_bounds: Rc::new(Cell::new(None)),
            #[cfg(test)]
            scrollback_number_bounds: Rc::new(Cell::new(None)),
            settings_scroll_drag: None,
            opacity_slider_bounds: Rc::new(Cell::new(None)),
            opacity_slider_dragging: false,
            #[cfg(test)]
            ligatures_switch_bounds: Rc::new(Cell::new(None)),
            terminal_colors_select_open: false,
            terminal_theme_choices: Vec::new(),
            terminal_theme_scroll: ScrollHandle::new(),
            terminal_colors_highlight: 0,
            terminal_colors_bounds: Rc::new(Cell::new(None)),
            mcp_client_tab: 0,
            settings_lock_setup: false,
            settings_lock_visible: [false; 3],
            settings_lock_error: String::new(),
            settings_save_error: None,
            agent_sound_error: String::new(),
            agent_sound_select_open: false,
            agent_sound_highlight: 0,
            agent_sound_select_bounds: Rc::new(Cell::new(None)),
            tunnel_session_select_open: false,
            tunnel_session_highlight: 0,
            tunnel_session_select_bounds: Rc::new(Cell::new(None)),
            auth_method_select_open: false,
            auth_method_highlight: 0,
            auth_method_select_bounds: Rc::new(Cell::new(None)),
            proxy_kind_select_open: false,
            proxy_kind_highlight: 0,
            proxy_kind_select_bounds: Rc::new(Cell::new(None)),
            jump_profile_select_open: false,
            jump_profile_highlight: 0,
            jump_profile_select_bounds: Rc::new(Cell::new(None)),
            jump_auth_select_open: false,
            jump_auth_highlight: 0,
            jump_auth_select_bounds: Rc::new(Cell::new(None)),
            ssh_password_visible: false,
            #[cfg(test)]
            agent_sound_preview_bounds: Rc::new(Cell::new(None)),
        }
    }

    pub(in crate::shell) fn is_top_dialog(&self, window: &Window, cx: &App) -> bool {
        let wb = self.workbench.read(cx);
        !wb.native_confirmation_open
            && wb.dialog_window.as_ref().is_some_and(|(_, handle)| {
                window.window_handle().downcast::<MetroDialogWindow>() == Some(*handle)
            })
    }

    pub(in crate::shell) fn close_self(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_top_dialog(window, cx) {
            self.workbench
                .update(cx, |wb, cx| wb.activate_top_dialog(cx));
            return;
        }
        let modal = self.modal;
        self.session_popup = None;
        self.tunnel_session_select_open = false;
        cx.notify();
        self.workbench.update(cx, |wb, wcx| {
            if modal == ActiveModal::Settings {
                wb.lock_password.zeroize();
                wb.lock_confirm.zeroize();
                wb.lock_current.zeroize();
            }
            wb.commit_number_edit(wcx);
            wb.on_dialog_closed(modal, wcx);
        });
        window.remove_window();
    }

    pub(in crate::shell) fn show_select_popup(
        &mut self,
        kind: DialogSelectPopup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder_count = self
            .workbench
            .read(cx)
            .explorer
            .folder_picker_rows(&self.folder_picker_folded)
            .len();
        if kind == DialogSelectPopup::TerminalFont {
            self.font_picker_fonts = metroterm_terminal::enumerate_terminal_fonts(window);
        } else if kind == DialogSelectPopup::UiFont {
            self.font_picker_fonts = window.text_system().all_font_names();
            self.font_picker_fonts.sort_unstable();
            self.font_picker_fonts.dedup();
        }
        if kind == DialogSelectPopup::TerminalColors {
            self.refresh_terminal_themes(cx);
        }
        let count = if kind == DialogSelectPopup::TerminalColors {
            self.terminal_theme_choices.len()
        } else if kind == DialogSelectPopup::JumpProfile {
            self.workbench.read(cx).ssh_explorer_profiles().len()
        } else {
            dialog_select_popup_row_count(
                kind,
                folder_count,
                available_local_shells().len(),
                self.font_picker_fonts.len(),
                self.workbench
                    .read(cx)
                    .tabs
                    .iter()
                    .filter(|tab| tab.profile.transport == TransportKind::Ssh)
                    .count(),
            )
        };
        let anchor = match kind {
            DialogSelectPopup::Folder => self.session_folder_bounds.get(),
            DialogSelectPopup::Shell => self.session_shell_bounds.get(),
            DialogSelectPopup::Term => self.session_term_bounds.get(),
            DialogSelectPopup::LogLevel => self.log_select_bounds.get(),
            DialogSelectPopup::AgentSound => self.agent_sound_select_bounds.get(),
            DialogSelectPopup::TunnelSession => self.tunnel_session_select_bounds.get(),
            DialogSelectPopup::TerminalColors => self.terminal_colors_bounds.get(),
            DialogSelectPopup::TerminalFont => self.font_select_bounds.get(),
            DialogSelectPopup::UiFont => self.ui_font_select_bounds.get(),
            DialogSelectPopup::AuthMethod => self.auth_method_select_bounds.get(),
            DialogSelectPopup::ProxyKind => self.proxy_kind_select_bounds.get(),
            DialogSelectPopup::JumpProfile => self.jump_profile_select_bounds.get(),
            DialogSelectPopup::JumpAuth => self.jump_auth_select_bounds.get(),
        };
        let Some(anchor) = anchor else {
            self.close_dialog_select_popups();
            self.workbench.update(cx, |wb, wcx| {
                wb.log_level_open = false;
                wcx.notify();
            });
            return;
        };
        let parent_handle = window.window_handle();
        let parent_origin = window.bounds().origin;
        let mut width = anchor.size.width;
        if matches!(
            kind,
            DialogSelectPopup::AuthMethod | DialogSelectPopup::JumpAuth
        ) {
            // The authentication list carries a label plus a short description
            // on every row; follow the text instead of the narrow trigger.
            width = width.max(Self::auth_popup_text_width(window));
        }
        let natural_height = create_select_menu_height_at_scale(count, window.scale_factor());
        let desired = if matches!(
            kind,
            DialogSelectPopup::TerminalFont
                | DialogSelectPopup::UiFont
                | DialogSelectPopup::TerminalColors
        ) {
            natural_height.min(320.0)
        } else {
            natural_height
        };
        // Right edge of the trigger in screen coordinates; the panel shares it
        // when the text makes it wider than the box.
        let anchor_right_x = parent_origin.x + anchor.origin.x + anchor.size.width;
        let mut origin = parent_origin
            + point(
                anchor.origin.x,
                anchor.origin.y + anchor.size.height + px(METRO_SELECT_GAP),
            );
        let mut height = px(desired);
        let mut opens_below = true;
        let screen = window.display(cx).map(|display| display.visible_bounds());
        if let Some(screen) = screen {
            let (_, _, top, actual, below) = create_select_popup_rect_fit(
                f32::from(origin.x - screen.origin.x),
                f32::from(parent_origin.y + anchor.origin.y - screen.origin.y),
                f32::from(width),
                f32::from(anchor.size.height),
                desired,
                f32::from(screen.size.height),
            );
            origin.y = screen.origin.y + px(top);
            height = px(actual);
            opens_below = below;
            width = width.min(screen.size.width - px(8.0));
        }
        // Keep the selection area attached to the trigger box: when it is wider
        // than the box, align its right edge with the trigger's right edge
        // instead of overhanging. Then keep it inside the screen.
        if width > anchor.size.width {
            origin.x = anchor_right_x - width;
        }
        if let Some(screen) = screen {
            origin.x = origin.x.max(screen.origin.x);
            if origin.x + width > screen.origin.x + screen.size.width {
                origin.x = screen.origin.x + screen.size.width - width;
            }
        }
        // Never let the dropdown extend into a system panel's reserved region.
        let origin =
            clamp_popup_to_work_area(window, cx, Bounds::new(origin, size(width, height))).origin;
        let select_scroll = if kind == DialogSelectPopup::Folder {
            SelectScrollState::new(self.folder_picker_scroll.clone())
        } else if kind == DialogSelectPopup::TerminalColors {
            SelectScrollState::new(self.terminal_theme_scroll.clone())
        } else {
            SelectScrollState::default()
        };
        let dialog = cx.entity();
        cx.defer(move |app| {
            let dlg = dialog.read(app);
            let wb = dlg.workbench.read(app);
            let still_open = !wb.native_confirmation_open
                && wb.layout.active_modal == Some(dlg.modal)
                && match kind {
                    DialogSelectPopup::Folder => dlg.session_popup == Some(SessionPopup::Folder),
                    DialogSelectPopup::Shell => dlg.session_popup == Some(SessionPopup::Shell),
                    DialogSelectPopup::Term => dlg.session_popup == Some(SessionPopup::Term),
                    DialogSelectPopup::LogLevel => wb.log_level_open,
                    DialogSelectPopup::AgentSound => dlg.agent_sound_select_open,
                    DialogSelectPopup::TunnelSession => dlg.tunnel_session_select_open,
                    DialogSelectPopup::TerminalColors => dlg.terminal_colors_select_open,
                    DialogSelectPopup::TerminalFont => wb.font_select_open,
                    DialogSelectPopup::UiFont => wb.ui_font_select_open,
                    DialogSelectPopup::AuthMethod => dlg.auth_method_select_open,
                    DialogSelectPopup::ProxyKind => dlg.proxy_kind_select_open,
                    DialogSelectPopup::JumpProfile => dlg.jump_profile_select_open,
                    DialogSelectPopup::JumpAuth => dlg.jump_auth_select_open,
                };
            if !still_open {
                return;
            }
            use gpui::popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions};
            let make_options = |kind| WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    origin,
                    size(width, height),
                ))),
                titlebar: None,
                kind,
                focus: false,
                show: true,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                window_background: WindowBackgroundAppearance::Opaque,
                ..Default::default()
            };
            let anchored = WindowKind::AnchoredPopup(PopupOptions {
                parent: parent_handle,
                anchor_rect: anchor,
                anchor: if opens_below {
                    PopupAnchor::BottomLeft
                } else {
                    PopupAnchor::TopLeft
                },
                gravity: if opens_below {
                    PopupGravity::BottomRight
                } else {
                    PopupGravity::TopRight
                },
                constraint_adjustment: PopupConstraintAdjustment::FLIP_Y
                    | PopupConstraintAdjustment::SLIDE_Y
                    | PopupConstraintAdjustment::SLIDE_X,
                offset: point(
                    px(0.0),
                    px(if opens_below {
                        METRO_SELECT_GAP
                    } else {
                        -METRO_SELECT_GAP
                    }),
                ),
                grab: false,
            });
            let open = |app: &mut App, options| {
                let parent = dialog.clone();
                let select_scroll = select_scroll.clone();
                app.open_window(options, move |_, pcx| {
                    pcx.new(|cx| {
                        cx.observe(&parent, |_, _, cx| cx.notify()).detach();
                        DialogSelectPopupWindow {
                            dialog: parent.downgrade(),
                            last_natural_height: px(natural_height),
                            kind,
                            select_scroll: select_scroll.clone(),
                        }
                    })
                })
            };
            if open(app, make_options(anchored)).is_err()
                && open(app, make_options(WindowKind::PopUp)).is_err()
            {
                dialog.update(app, |dlg, cx| {
                    dlg.close_dialog_select_popups();
                    dlg.workbench.update(cx, |wb, wcx| {
                        wb.log_level_open = false;
                        wb.font_select_open = false;
                        wb.ui_font_select_open = false;
                        wcx.notify();
                    });
                    cx.notify();
                });
            }
        });
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(in crate::shell) fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        if self.settings_lock_setup {
            match ks.key.as_str() {
                "escape" => {
                    self.close_settings_lock_setup(cx);
                    cx.stop_propagation();
                    return;
                }
                "enter" | "return" => {
                    self.save_settings_lock_password(false, cx);
                    cx.stop_propagation();
                    return;
                }
                "tab" => {
                    self.workbench.update(cx, |wb, wcx| {
                        wb.active_input = match wb.active_input {
                            ActiveTextInput::LockCurrent => ActiveTextInput::LockPassword,
                            ActiveTextInput::LockPassword => ActiveTextInput::LockConfirm,
                            _ if wb.lock_settings.has_password() => ActiveTextInput::LockCurrent,
                            _ => ActiveTextInput::LockPassword,
                        };
                        wb.edit_field = ActiveTextInput::None;
                        wcx.notify();
                    });
                    cx.stop_propagation();
                    return;
                }
                _ => {
                    self.workbench
                        .update(cx, |wb, wcx| wb.handle_text_input_key(event, window, wcx));
                    cx.stop_propagation();
                    return;
                }
            }
        }
        if self.modal == ActiveModal::Snippets && self.snippet_add_open {
            match ks.key.as_str() {
                "escape" => {
                    self.close_snippet_form(cx);
                    cx.stop_propagation();
                    return;
                }
                "enter" | "return" => {
                    self.submit_snippet_form(cx);
                    cx.stop_propagation();
                    return;
                }
                "tab" => {
                    self.workbench.update(cx, |wb, wcx| {
                        wb.commit_number_edit(wcx);
                        wb.active_input = match wb.active_input {
                            ActiveTextInput::SnippetTitle => ActiveTextInput::SnippetCommand,
                            _ => ActiveTextInput::SnippetTitle,
                        };
                        wb.edit_field = ActiveTextInput::None;
                        wb.input_caret_on = true;
                        wcx.notify();
                    });
                    cx.stop_propagation();
                    return;
                }
                _ => {
                    self.workbench
                        .update(cx, |wb, wcx| wb.handle_text_input_key(event, window, wcx));
                    cx.stop_propagation();
                    return;
                }
            }
        }
        if self.modal == ActiveModal::JumpHost {
            if self.jump_auth_select_open {
                let last = SshAuthPreference::ALL.len() - 1;
                match ks.key.as_str() {
                    "escape" => {
                        self.jump_auth_select_open = false;
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                    "up" | "down" | "home" | "end" => {
                        self.jump_auth_highlight =
                            select_highlight_next(self.jump_auth_highlight, ks.key.as_str(), last);
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                    "enter" | "return" | "space" => {
                        let choice = SshAuthPreference::ALL[self.jump_auth_highlight];
                        self.jump_auth_select_open = false;
                        self.workbench.update(cx, |wb, wcx| {
                            wb.jump_auth = choice;
                            if choice != SshAuthPreference::Password {
                                wb.jump_password.zeroize();
                                wb.jump_remember_password = false;
                            }
                            if !matches!(
                                choice,
                                SshAuthPreference::Auto | SshAuthPreference::PrivateKey
                            ) {
                                wb.jump_identity_file.clear();
                            }
                            wcx.notify();
                        });
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                    _ => {}
                }
            }
            match ks.key.as_str() {
                "escape" => {
                    self.close_self(window, cx);
                    cx.stop_propagation();
                    return;
                }
                "enter" | "return" => {
                    let error = self.workbench.update(cx, |wb, wcx| {
                        let error = wb.add_jump_host_from_form();
                        wb.status_message = error.clone();
                        wcx.notify();
                        error
                    });
                    if error.is_empty() {
                        self.close_self(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                _ => {
                    self.workbench
                        .update(cx, |wb, wcx| wb.handle_text_input_key(event, window, wcx));
                    cx.stop_propagation();
                    return;
                }
            }
        }
        if self.modal == ActiveModal::LogSettings && self.workbench.read(cx).log_level_open {
            if ks.key == "escape" || ks.key == "enter" || ks.key == "return" {
                self.workbench.update(cx, |wb, wcx| {
                    wb.log_level_open = false;
                    wcx.notify();
                });
                cx.stop_propagation();
                return;
            }
            let direction = match ks.key.as_str() {
                "up" => -1,
                "down" => 1,
                _ => 0,
            };
            if direction != 0 {
                self.workbench.update(cx, |wb, wcx| {
                    let current = LogLevel::ALL
                        .iter()
                        .position(|level| *level == wb.log_draft.level)
                        .unwrap_or(0);
                    let next = (current as isize + direction)
                        .clamp(0, LogLevel::ALL.len() as isize - 1)
                        as usize;
                    wb.log_draft.level = LogLevel::ALL[next];
                    wcx.notify();
                });
                cx.stop_propagation();
                return;
            }
        }
        if self.terminal_colors_select_open {
            match ks.key.as_str() {
                "escape" => {
                    self.terminal_colors_select_open = false;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "up" | "down" | "home" | "end" => {
                    let last = self.terminal_theme_choices.len().saturating_sub(1);
                    self.terminal_colors_highlight = select_highlight_next(
                        self.terminal_colors_highlight,
                        ks.key.as_str(),
                        last,
                    );
                    self.terminal_theme_scroll
                        .scroll_to_item(self.terminal_colors_highlight);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "enter" | "return" | "space" => {
                    self.select_terminal_colors(self.terminal_colors_highlight, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        if self.agent_sound_select_open {
            match ks.key.as_str() {
                "escape" => {
                    self.agent_sound_select_open = false;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "up" | "down" | "home" | "end" => {
                    let last = crate::shell::agent::AgentSound::SELECTABLE.len() - 1;
                    self.agent_sound_highlight =
                        select_highlight_next(self.agent_sound_highlight, ks.key.as_str(), last);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "enter" | "return" | "space" => {
                    let sound =
                        crate::shell::agent::AgentSound::SELECTABLE[self.agent_sound_highlight];
                    self.agent_sound_select_open = false;
                    self.agent_sound_error.clear();
                    self.workbench.update(cx, |wb, wcx| {
                        wb.preferences_draft.agent_sound_choice = sound;
                        if wb.preferences_draft.agent_sound != crate::shell::agent::AgentSound::Off
                        {
                            wb.preferences_draft.agent_sound = sound;
                        }
                        wcx.notify();
                    });
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        if self.tunnel_session_select_open {
            let ssh_tabs: Vec<String> = self
                .workbench
                .read(cx)
                .tabs
                .iter()
                .filter(|tab| tab.profile.transport == TransportKind::Ssh)
                .map(|tab| tab.id.clone())
                .collect();
            match ks.key.as_str() {
                "escape" => {
                    self.tunnel_session_select_open = false;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "up" | "down" | "home" | "end" => {
                    if ssh_tabs.is_empty() {
                        self.tunnel_session_select_open = false;
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                    let last = ssh_tabs.len() - 1;
                    self.tunnel_session_highlight =
                        select_highlight_next(self.tunnel_session_highlight, ks.key.as_str(), last);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "enter" | "return" | "space" => {
                    let id = ssh_tabs.get(self.tunnel_session_highlight).cloned();
                    if let Some(id) = id {
                        self.tunnel_session_select_open = false;
                        self.workbench.update(cx, |wb, wcx| {
                            wb.tunnels.draft.session_tab = Some(id);
                            wcx.notify();
                        });
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                }
                _ => {}
            }
        }
        if self.auth_method_select_open {
            let last = SshAuthPreference::ALL.len() - 1;
            match ks.key.as_str() {
                "escape" => {
                    self.auth_method_select_open = false;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "up" | "down" | "home" | "end" => {
                    self.auth_method_highlight =
                        select_highlight_next(self.auth_method_highlight, ks.key.as_str(), last);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "enter" | "return" | "space" => {
                    let choice = SshAuthPreference::ALL[self.auth_method_highlight];
                    self.auth_method_select_open = false;
                    self.workbench.update(cx, |wb, wcx| {
                        wb.set_draft_ssh_auth(choice);
                        wcx.notify();
                    });
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        if self.proxy_kind_select_open {
            let last = ProxyKind::ALL.len() - 1;
            match ks.key.as_str() {
                "escape" => {
                    self.proxy_kind_select_open = false;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "up" | "down" | "home" | "end" => {
                    self.proxy_kind_highlight =
                        select_highlight_next(self.proxy_kind_highlight, ks.key.as_str(), last);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "enter" | "return" | "space" => {
                    let choice = ProxyKind::ALL[self.proxy_kind_highlight];
                    self.proxy_kind_select_open = false;
                    self.workbench.update(cx, |wb, wcx| {
                        wb.commit_number_edit(wcx);
                        wb.set_draft_proxy_kind(choice);
                        wcx.notify();
                    });
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        if self.jump_profile_select_open {
            let profiles = self.workbench.read(cx).ssh_explorer_profiles();
            let last = profiles.len().saturating_sub(1);
            match ks.key.as_str() {
                "escape" => {
                    self.jump_profile_select_open = false;
                    self.jump_auth_select_open = false;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "up" | "down" | "home" | "end" => {
                    self.jump_profile_highlight =
                        select_highlight_next(self.jump_profile_highlight, ks.key.as_str(), last);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "enter" | "return" | "space" => {
                    // Multi-select: toggling keeps the menu open so several
                    // profiles can be added or removed in one pass.
                    let chosen = profiles.get(self.jump_profile_highlight).cloned();
                    if let Some(profile) = chosen {
                        self.workbench.update(cx, |wb, wcx| {
                            let error = wb.toggle_jump_host_from_profile(&profile);
                            wb.status_message = error;
                            wcx.notify();
                        });
                    }
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        if self.handle_folder_picker_key(ks.key.as_str(), cx) {
            cx.stop_propagation();
            return;
        }
        if ks.key == "escape" && self.session_popup.take().is_some() {
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if ks.key == "escape" {
            self.close_self(window, cx);
            return;
        }
        if ks.modifiers.control && ks.modifiers.shift && ks.key.eq_ignore_ascii_case("k") {
            self.workbench.update(cx, |wb, wcx| {
                let next = wb.layout.theme_mode.next();
                wb.set_theme_mode(next, wcx);
            });
            return;
        }
        if self.modal == ActiveModal::CommandPalette && (ks.key == "enter" || ks.key == "return") {
            let (query, commands) = {
                let wb = self.workbench.read(cx);
                (wb.palette_query.to_lowercase(), Self::palette_commands(&wb))
            };
            if let Some(command) = commands.into_iter().find(|command| {
                !command.disabled && (query.is_empty() || command.keywords.to_lowercase().contains(&query))
            }) {
                self.run_palette_command(command.code, window, cx);
            }
            return;
        }
        if matches!(
            self.workbench.read(cx).active_input,
            ActiveTextInput::NumberField(_)
        ) && (ks.key == "enter" || ks.key == "return")
        {
            self.workbench
                .update(cx, |wb, wcx| wb.handle_text_input_key(event, window, wcx));
            return;
        }
        if self.modal == ActiveModal::Tunnels && ks.key == "tab" {
            let reverse = ks.modifiers.shift;
            self.workbench.update(cx, |wb, wcx| {
                let dynamic = wb.tunnel_draft_is_dynamic();
                let fields = if dynamic {
                    vec![
                        ActiveTextInput::TunnelName,
                        ActiveTextInput::TunnelBind,
                        ActiveTextInput::TunnelBindPort,
                    ]
                } else {
                    vec![
                        ActiveTextInput::TunnelName,
                        ActiveTextInput::TunnelBind,
                        ActiveTextInput::TunnelBindPort,
                        ActiveTextInput::TunnelTarget,
                        ActiveTextInput::TunnelTargetPort,
                    ]
                };
                let index = fields.iter().position(|field| *field == wb.active_input);
                let next = match (index, reverse) {
                    (Some(i), false) => (i + 1) % fields.len(),
                    (Some(i), true) => (i + fields.len() - 1) % fields.len(),
                    (None, true) => fields.len() - 1,
                    (None, false) => 0,
                };
                wb.active_input = fields[next];
                wb.edit_field = ActiveTextInput::None;
                wb.input_caret_on = true;
                wcx.notify();
            });
            cx.stop_propagation();
            return;
        }
        if self.modal == ActiveModal::NewSession {
            if matches!(
                self.workbench.read(cx).active_input,
                ActiveTextInput::ProxyTestPassword
            ) && (ks.key == "enter" || ks.key == "return")
            {
                self.test_proxy(cx);
                cx.stop_propagation();
                return;
            }
            if self.session_popup.is_some() && (ks.key == "enter" || ks.key == "return") {
                cx.stop_propagation();
                return;
            }
            if ks.key == "tab" {
                self.workbench.update(cx, |wb, wcx| {
                    wb.commit_number_edit(wcx);
                    wb.active_input = match wb.active_input {
                        ActiveTextInput::NewSessionName => ActiveTextInput::NewSessionHost,
                        ActiveTextInput::NewSessionHost
                            if wb.draft_transport == TransportKind::Ssh =>
                        {
                            ActiveTextInput::NewSessionUser
                        }
                        ActiveTextInput::NewSessionHost
                            if matches!(
                                wb.draft_transport,
                                TransportKind::Telnet | TransportKind::RawTcp
                            ) =>
                        {
                            ActiveTextInput::NumberField("ns-port")
                        }
                        ActiveTextInput::NewSessionHost
                            if wb.draft_transport == TransportKind::Serial =>
                        {
                            ActiveTextInput::NumberField("ns-baud")
                        }
                        ActiveTextInput::NewSessionUser => ActiveTextInput::NumberField("ns-port"),
                        _ => ActiveTextInput::NewSessionName,
                    };
                    if let ActiveTextInput::NumberField(field) = wb.active_input {
                        wb.start_number_edit(field, wcx);
                    }
                    wb.input_caret_on = true;
                    wcx.notify();
                });
                return;
            }
            if ks.key == "enter" || ks.key == "return" {
                self.workbench.update(cx, |wb, wcx| {
                    wb.submit_new_session_draft(wcx);
                });
                return;
            }
        }
        self.workbench.update(cx, |wb, wcx| {
            wb.handle_text_input_key(event, window, wcx);
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn render_dialog_number_input(
        &self,
        id_base: &'static str,
        width_px: f32,
        height_px: f32,
        value_text: String,
        unit_suffix: Option<&'static str>,
        at_min: bool,
        at_max: bool,
        is_focused: bool,
        ui: &UiTokens,
        on_step: impl Fn(&mut Workbench, i32, &mut Context<Workbench>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let on_step = Rc::new(on_step);
        let step_up = on_step.clone();
        let step_dn = on_step.clone();
        let step_wheel = on_step;
        #[cfg(test)]
        let scrollback_probe = self.scrollback_number_bounds.clone();

        let (value_before, value_after, value_selected) = self
            .workbench
            .read(cx)
            .number_display_parts(id_base, value_text, is_focused);
        let caret_on = self.workbench.read(cx).input_caret_on;
        let hover_part = self
            .hovered_stepper
            .and_then(|(id, part)| (id == id_base).then_some(part));
        let box_hovered = hover_part.is_some();
        let up_hovered = hover_part == Some(StepperHoverPart::Up) && !at_max;
        let dn_hovered = hover_part == Some(StepperHoverPart::Down) && !at_min;

        let dark = self.workbench.read(cx).layout.theme_mode == MetroThemeMode::Dark;
        let (line_col, focus_col, bg_col, hover_bg, btn_hover_bg, text_col) =
            Workbench::stepper_base_colors(dark, is_focused, box_hovered, ui);

        let up_col = to_hsla(if dark {
            if at_max {
                ui.muted.with_alpha(89)
            } else if up_hovered {
                ui.ink
            } else {
                ui.muted
            }
        } else {
            Workbench::resolve_stepper_arrow_rgb(ui, at_max, is_focused, box_hovered, up_hovered)
        });
        let dn_col = to_hsla(if dark {
            if at_min {
                ui.muted.with_alpha(89)
            } else if dn_hovered {
                ui.ink
            } else {
                ui.muted
            }
        } else {
            Workbench::resolve_stepper_arrow_rgb(ui, at_min, is_focused, box_hovered, dn_hovered)
        });

        create_number_field(
            SharedString::from(format!("dlg-{id_base}-box")),
            width_px,
            height_px,
            bg_col,
            if is_focused || box_hovered {
                focus_col
            } else {
                line_col
            },
            focus_col,
            hover_bg,
        )
        .relative()
        .when(cfg!(test) && id_base == "pref-scrollback", |el| {
            #[cfg(test)]
            {
                el.child(settings_button_probe(scrollback_probe))
            }
            #[cfg(not(test))]
            {
                el
            }
        })
        .on_hover(cx.listener(move |this, hovered: &bool, _, dcx| {
            if *hovered {
                if this.hovered_stepper.map(|(i, _)| i) != Some(id_base) {
                    this.hovered_stepper = Some((id_base, StepperHoverPart::Box));
                    dcx.notify();
                }
            } else if this.hovered_stepper.map(|(i, _)| i) == Some(id_base) {
                this.hovered_stepper = None;
                dcx.notify();
            }
        }))
        .on_click(cx.listener(move |this, _, window, dcx| {
            window.focus(&this.focus_handle, dcx);
            this.workbench.update(dcx, |wb, wcx| {
                wb.start_number_edit(id_base, wcx);
                wcx.notify();
            });
        }))
        .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, dcx| {
            // A wheel over an unfocused field belongs to its scrollable parent.
            if this.workbench.read(dcx).active_input != ActiveTextInput::NumberField(id_base)
                || !this.focus_handle.is_focused(window)
                || !window.is_window_active()
            {
                return;
            }
            let raw_y = match ev.delta {
                ScrollDelta::Lines(pt) => pt.y,
                ScrollDelta::Pixels(pt) => pt.y / px(18.0),
            };
            if raw_y.abs() >= 0.05 {
                let mult = if ev.modifiers.shift { 10 } else { 1 };
                let delta = if raw_y > 0.0 { mult } else { -mult };
                let cb = step_wheel.clone();
                this.workbench.update(dcx, |wb, wcx| {
                    wb.commit_number_edit(wcx);
                    cb(wb, delta, wcx);
                    wb.start_number_edit(id_base, wcx);
                });
            }
            dcx.stop_propagation();
        }))
        .child(
            create_number_value_area()
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .child(self.workbench.read(cx).interactive_edit_value(
                            ActiveTextInput::NumberField(id_base),
                            format!("{}{}", value_before, value_after),
                            0,
                            Workbench::render_number_value(
                                value_before,
                                value_after,
                                value_selected,
                                is_focused && caret_on,
                                text_col,
                                to_hsla(ui.caret),
                                to_hsla(ui.control_focus),
                            ),
                            self.workbench.clone(),
                            self.focus_handle.clone(),
                        )),
                )
                .when_some(unit_suffix, |el, u| {
                    el.child(
                        div()
                            .text_size(metroterm_ui::ui_text_size(11.0))
                            .text_color(to_hsla(ui.muted))
                            .child(u),
                    )
                }),
        )
        .child(
            create_number_stepper(
                if dark { 16.0 } else { 17.0 },
                line_col,
                if dark {
                    gpui::transparent_black()
                } else {
                    to_hsla(ui.control_hover)
                },
            )
            .child(
                create_number_step(SharedString::from(format!("dlg-{id_base}-up")))
                    .when(!at_max, |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.bg(btn_hover_bg))
                            .on_hover(cx.listener(move |this, hovered: &bool, _, dcx| {
                                this.hovered_stepper = Some((
                                    id_base,
                                    if *hovered {
                                        StepperHoverPart::Up
                                    } else {
                                        StepperHoverPart::Box
                                    },
                                ));
                                dcx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, window, dcx| {
                                    window.focus(&this.focus_handle, dcx);
                                    let mult = if ev.modifiers.shift { 10 } else { 1 };
                                    let cb = step_up.clone();
                                    this.workbench.update(dcx, |wb, wcx| {
                                        wb.commit_number_edit(wcx);
                                        cb(wb, mult, wcx);
                                        wb.start_number_edit(id_base, wcx);
                                    });
                                    dcx.stop_propagation();
                                }),
                            )
                    })
                    .child(create_icon(IconName::StepperUp, 9.0, up_col)),
            )
            .child(div().w_full().h(px(1.0)).bg(line_col))
            .child(
                create_number_step(SharedString::from(format!("dlg-{id_base}-dn")))
                    .when(!at_min, |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.bg(btn_hover_bg))
                            .on_hover(cx.listener(move |this, hovered: &bool, _, dcx| {
                                this.hovered_stepper = Some((
                                    id_base,
                                    if *hovered {
                                        StepperHoverPart::Down
                                    } else {
                                        StepperHoverPart::Box
                                    },
                                ));
                                dcx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, window, dcx| {
                                    window.focus(&this.focus_handle, dcx);
                                    let mult = if ev.modifiers.shift { -10 } else { -1 };
                                    let cb = step_dn.clone();
                                    this.workbench.update(dcx, |wb, wcx| {
                                        wb.commit_number_edit(wcx);
                                        cb(wb, mult, wcx);
                                        wb.start_number_edit(id_base, wcx);
                                    });
                                    dcx.stop_propagation();
                                }),
                            )
                    })
                    .child(create_icon(IconName::StepperDown, 9.0, dn_col)),
            ),
        )
    }

    pub(in crate::shell) fn render_command_palette_body(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let wb = self.workbench.read(cx);
        let ui = wb.theme.ui;
        let query_raw = wb.palette_query.clone();
        let q = query_raw.to_lowercase();
        let is_search_focused = wb.active_input == ActiveTextInput::PaletteSearch;
        let commands = Self::palette_commands(&wb);

        create_dialog_body()
            .child(
                create_dialog_content()
                    .child(
                        create_dialog_scroll_content("dlg-palette-scroll")
                            .track_scroll(&self.scroll_handle)
                            .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| cx.notify()))
                            .gap(px(4.0))
                            .child(
                                create_form_field(
                                    div()
                                        .id("palette-search-input")
                                        .relative()
                                        .when(is_search_focused, |el| {
                                            el.child(ime::anchor(
                                                cx.entity(),
                                                self.focus_handle.clone(),
                                            ))
                                        })
                                        .h(px(METRO_COMPACT_FORM_HEIGHT))
                                        .flex_shrink_0()
                                        .px(px(8.0)),
                                    &ui,
                                    is_search_focused,
                                )
                                .cursor_text()
                                .flex()
                                .items_center()
                                .text_size(metroterm_ui::ui_text_size(12.0))
                                .text_color(to_hsla(ui.ink))
                                .on_click(cx.listener(|this, _, window, dcx| {
                                    window.focus(&this.focus_handle, dcx);
                                    this.workbench.update(dcx, |wb, wcx| {
                                        wb.commit_number_edit(wcx);
                                        wb.active_input = ActiveTextInput::PaletteSearch;
                                        wb.edit_field = ActiveTextInput::None;
                                        wb.input_caret_on = true;
                                        wcx.notify();
                                    });
                                }))
                                .child(div().mr(px(METRO_INPUT_ICON_GAP)).child(create_icon(
                                    IconName::Search,
                                    14.0,
                                    to_hsla(ui.muted),
                                )))
                                .child(wb.interactive_edit_value(
                                    ActiveTextInput::PaletteSearch,
                                    query_raw.clone(),
                                    0,
                                    wb.edit_value_view(
                                        ActiveTextInput::PaletteSearch,
                                        &query_raw,
                                        if query_raw.is_empty() && !is_search_focused {
                                            "输入命令名称检索…"
                                        } else {
                                            &query_raw
                                        },
                                    ),
                                    self.workbench.clone(),
                                    self.focus_handle.clone(),
                                )),
                            )
                            .children(
                                commands
                                    .into_iter()
                                    .filter(|command| q.is_empty() || command.keywords.to_lowercase().contains(&q))
                                    .map(|command| {
                                        let title = command.title;
                                        let shortcut = command.shortcut;
                                        let code = command.code;
                                        let disabled = command.disabled;
                                        div()
                                            .id(("pal-item", usize::from(code)))
                                            .h(px(25.0))
                                            .flex_shrink_0()
                                            .px(px(8.0))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .hover(move |s| s.bg(to_hsla(ui.menu_hover)))
                                            .when(disabled, |el| el.opacity(0.5))
                                            .when(!disabled, |el| el.cursor_pointer())
                                            .on_click(cx.listener(move |this, _, window, dcx| {
                                                if !disabled {
                                                    this.run_palette_command(code, window, dcx);
                                                }
                                            }))
                                            .child(
                                                div()
                                                    .text_size(metroterm_ui::ui_text_size(12.0))
                                                    .text_color(to_hsla(ui.ink))
                                                    .child(title),
                                            )
                                            .child(
                                                div()
                                                    .text_size(metroterm_ui::ui_text_size(11.0))
                                                    .text_color(to_hsla(ui.muted))
                                                    .child(shortcut),
                                            )
                                    }),
                            ),
                    )
                    .child(self.render_dialog_scrollbar(&ui, cx)),
            )
            .child(
                create_dialog_footer(&ui).child(
                    create_dialog_secondary_button("palette-close", &ui)
                        .on_click(cx.listener(|this, _, window, dcx| this.close_self(window, dcx)))
                        .child(tr("Close")),
                ),
            )
    }

    /// Close every dropdown owned by this dialog, including the session shell /
    /// folder popup. Returns whether any was open so callers can skip a redraw.
    fn close_dialog_select_popups(&mut self) -> bool {
        let mut changed = self.session_popup.take().is_some();
        for open in [
            &mut self.agent_sound_select_open,
            &mut self.terminal_colors_select_open,
            &mut self.tunnel_session_select_open,
            &mut self.auth_method_select_open,
            &mut self.proxy_kind_select_open,
            &mut self.jump_profile_select_open,
            &mut self.jump_auth_select_open,
        ] {
            changed |= std::mem::replace(open, false);
        }
        changed
    }

    /// Dismiss every select / dropdown popup owned by this dialog. Called when the
    /// outer scroll container moves so a dropdown never stays anchored to a
    /// trigger that has scrolled away. Mirrors the basic select components.
    pub(crate) fn dismiss_dialog_select_popups(&mut self, cx: &mut Context<Self>) {
        let changed = self.close_dialog_select_popups();
        let workbench_changed = self.workbench.update(cx, |wb, wcx| {
            let changed = wb.font_select_open || wb.ui_font_select_open || wb.log_level_open;
            if changed {
                wb.font_select_open = false;
                wb.ui_font_select_open = false;
                wb.log_level_open = false;
                wcx.notify();
            }
            changed
        });
        if changed || workbench_changed {
            cx.notify();
        }
    }

    pub(in crate::shell) fn render_dialog_scrollbar(
        &self,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let handle = self.scroll_handle.clone();
        let paint_handle = handle.clone();
        let click_handle = handle.clone();
        let wheel_handle = handle.clone();
        let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let paint_bounds = bounds.clone();
        let thumb_color = to_hsla(if self.settings_scroll_drag.is_some() {
            ui.sb_thumb_active
        } else {
            ui.sb_thumb
        });
        div()
            .absolute()
            .top_0()
            .right(px(2.0))
            .bottom_0()
            .w(px(10.0))
            .child(
                canvas(
                    move |b, _, _| {
                        paint_bounds.set(Some(b));
                        (
                            paint_handle.offset().y / px(1.0),
                            paint_handle.max_offset().y / px(1.0),
                        )
                    },
                    move |bounds: Bounds<Pixels>,
                          (offset, maximum): (f32, f32),
                          window: &mut Window,
                          _| {
                        if maximum <= 1.0 {
                            return;
                        }
                        let geometry = create_scrollbar_geometry(
                            bounds.size.height / px(1.0),
                            maximum,
                            offset,
                        );
                        let thumb = geometry.thumb_size;
                        let y = geometry.thumb_start;
                        window.paint_quad(fill(
                            Bounds::new(
                                point(bounds.origin.x + px(2.0), bounds.origin.y + px(y)),
                                size(px(6.0), px(thumb)),
                            ),
                            thumb_color,
                        ));
                    },
                )
                .size_full(),
            )
            .child(
                div()
                    .id("settings-scrollbar")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
                        Workbench::apply_vertical_wheel_to_handle(&wheel_handle, ev);
                        this.dismiss_dialog_select_popups(cx);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            let maximum = click_handle.max_offset().y / px(1.0);
                            let Some(b) = bounds.get() else {
                                return;
                            };
                            if maximum <= 1.0 {
                                return;
                            }
                            let offset = click_handle.offset().y / px(1.0);
                            let geometry =
                                create_scrollbar_geometry(b.size.height / px(1.0), maximum, offset);
                            let thumb = geometry.thumb_size;
                            let travel = geometry.travel.max(1.0);
                            let top = geometry.thumb_start;
                            let relative_y = (ev.position.y - b.origin.y) / px(1.0);
                            let start = if relative_y >= top && relative_y <= top + thumb {
                                offset
                            } else {
                                let next = -((relative_y - thumb * 0.5 - geometry.inset) / travel)
                                    .clamp(0.0, 1.0)
                                    * maximum;
                                click_handle.set_offset(point(click_handle.offset().x, px(next)));
                                next
                            };
                            this.settings_scroll_drag =
                                Some((ev.position.y / px(1.0), start, travel));
                            this.dismiss_dialog_select_popups(cx);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
            )
    }
}

impl Drop for MetroDialogWindow {
    fn drop(&mut self) {
        if let Some(cancel) = self.proxy_test_cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
    }
}

impl Focusable for MetroDialogWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for MetroDialogWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (ui, m, accent) = {
            let wb = self.workbench.read(cx);
            (wb.theme.ui, wb.theme.metrics, wb.active_accent())
        };
        let title =
            if self.modal == ActiveModal::NewSession && self.workbench.read(cx).editing_defaults {
                tr("Default session settings")
            } else if self.modal == ActiveModal::NewSession
                && self.workbench.read(cx).saving_as_profile.is_some()
            {
                tr("Save Session As…")
            } else if self.modal == ActiveModal::NewSession
                && self.workbench.read(cx).editing_profile_id.is_some()
            {
                tr(match self.workbench.read(cx).draft_transport {
                    TransportKind::Local => "Local shell",
                    TransportKind::Ssh => "SSH connection",
                    TransportKind::Telnet => "Telnet connection",
                    TransportKind::RawTcp => "TCP connection",
                    TransportKind::Serial => "Serial port",
                })
            } else if self.modal == ActiveModal::Tunnels {
                if self.workbench.read(cx).tunnels.tunnel_editing() {
                    tr("Edit tunnel")
                } else {
                    tr("New tunnel")
                }
            } else if self.modal == ActiveModal::JumpHost
                && self.workbench.read(cx).editing_jump_index.is_some()
            {
                tr("Edit jump host")
            } else {
                Workbench::modal_title(self.modal)
            };

        let body: AnyElement = match self.modal {
            ActiveModal::CommandPalette => self.render_command_palette_body(cx).into_any_element(),
            ActiveModal::FocusMode => self.render_focus_settings(cx).into_any_element(),
            ActiveModal::NewSession => self.render_new_session_body(cx).into_any_element(),
            ActiveModal::Settings => self.render_settings_body(window, cx).into_any_element(),
            ActiveModal::LogSettings => self.render_log_settings_body(cx).into_any_element(),
            ActiveModal::ProxySettings => self.render_global_proxy_body(cx).into_any_element(),
            ActiveModal::Tunnels => self.render_tunnels_dialog_body(cx).into_any_element(),
            ActiveModal::Snippets => self.render_snippets_dialog_body(cx).into_any_element(),
            ActiveModal::About => self.render_about_dialog_body(&ui, cx).into_any_element(),
            ActiveModal::McpApproval => self.render_mcp_approval_body(&ui, cx).into_any_element(),
            ActiveModal::JumpHost => self.render_jump_host_body(&ui, cx).into_any_element(),
        };

        let custom_chrome = Self::uses_custom_chrome(window.window_decorations());
        let category = tr(match self.modal {
            ActiveModal::NewSession if self.workbench.read(cx).editing_profile_id.is_some() => {
                "PROPERTIES"
            }
            ActiveModal::NewSession | ActiveModal::LogSettings | ActiveModal::ProxySettings => {
                "Session"
            }
            ActiveModal::Settings => "Preferences",
            ActiveModal::FocusMode => "View",
            ActiveModal::CommandPalette => "Command",
            ActiveModal::Tunnels => "Tunnels",
            ActiveModal::Snippets => "Snippets",
            ActiveModal::About => "Help",
            ActiveModal::McpApproval => "Approval",
            ActiveModal::JumpHost => "Session",
        });
        let (left, right, top, bottom) = apply_shadow_margins(window, WINDOW_SHADOW_INSET);
        let resize_handles = if matches!(
            self.modal,
            ActiveModal::CommandPalette
                | ActiveModal::FocusMode
                | ActiveModal::ProxySettings
                | ActiveModal::Settings
                | ActiveModal::Tunnels
                | ActiveModal::Snippets
        ) {
            self.workbench
                .read(cx)
                .render_client_window_resize_handles(window, false)
        } else {
            None
        };
        let content = dialog_surface(div().id("metro-dialog-window-root"), &ui)
            .key_context("MetroDialogWindow")
            .track_focus(&self.focus_handle)
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| {
                if !this.is_top_dialog(window, cx) {
                    this.workbench
                        .update(cx, |wb, cx| wb.activate_top_dialog(cx));
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(|this, _, window, cx| {
                if !this.is_top_dialog(window, cx) {
                    this.workbench
                        .update(cx, |wb, cx| wb.activate_top_dialog(cx));
                    cx.stop_propagation();
                }
            }))
            .font_family(Workbench::ui_font_family(window))
            .text_color(to_hsla(ui.ink))
            .text_size(px(m.ui_font_size))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, dcx| {
                    let inside_anchor = match this.session_popup {
                        Some(SessionPopup::Folder) => this.session_folder_bounds.get(),
                        Some(SessionPopup::Shell) => {
                            this.session_shell_bounds.get().map(|mut bounds| {
                                let button_width = px(32.0).min(bounds.size.width);
                                bounds.origin.x += bounds.size.width - button_width;
                                bounds.size.width = button_width;
                                bounds
                            })
                        }
                        Some(SessionPopup::Term) => {
                            this.session_term_bounds.get().map(|mut bounds| {
                                let button_width = px(32.0).min(bounds.size.width);
                                bounds.origin.x += bounds.size.width - button_width;
                                bounds.size.width = button_width;
                                bounds
                            })
                        }
                        None => this
                            .log_select_bounds
                            .get()
                            .filter(|_| this.workbench.read(dcx).log_level_open)
                            .or_else(|| {
                                this.font_select_bounds
                                    .get()
                                    .filter(|_| this.workbench.read(dcx).font_select_open)
                            })
                            .or_else(|| {
                                this.agent_sound_select_bounds
                                    .get()
                                    .filter(|_| this.agent_sound_select_open)
                            })
                            .or_else(|| {
                                this.terminal_colors_bounds
                                    .get()
                                    .filter(|_| this.terminal_colors_select_open)
                            })
                            .or_else(|| {
                                this.tunnel_session_select_bounds
                                    .get()
                                    .filter(|_| this.tunnel_session_select_open)
                            })
                            .or_else(|| {
                                this.auth_method_select_bounds
                                    .get()
                                    .filter(|_| this.auth_method_select_open)
                            })
                            .or_else(|| {
                                this.proxy_kind_select_bounds
                                    .get()
                                    .filter(|_| this.proxy_kind_select_open)
                            })
                            .or_else(|| {
                                this.jump_profile_select_bounds
                                    .get()
                                    .filter(|_| this.jump_profile_select_open)
                            })
                            .or_else(|| {
                                this.ui_font_select_bounds
                                    .get()
                                    .filter(|_| this.workbench.read(dcx).ui_font_select_open)
                            }),
                    }
                    .is_some_and(|bounds| bounds.contains(&event.position));
                    if !inside_anchor {
                        this.close_dialog_select_popups();
                        this.workbench.update(dcx, |wb, wcx| {
                            if wb.log_level_open || wb.font_select_open || wb.ui_font_select_open {
                                wb.log_level_open = false;
                                wb.font_select_open = false;
                                wb.ui_font_select_open = false;
                                wcx.notify();
                            }
                        });
                        dcx.notify();
                    }
                    this.workbench.update(dcx, |wb, wcx| {
                        if wb.active_input != ActiveTextInput::None {
                            wb.commit_number_edit(wcx);
                            wb.active_input = ActiveTextInput::None;
                            wcx.notify();
                        }
                    });
                }),
            )
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if this.opacity_slider_dragging && ev.pressed_button == Some(MouseButton::Left) {
                    if let Some(bounds) = this.opacity_slider_bounds.get() {
                        let value = opacity::opacity_from_position(ev.position.x, bounds);
                        this.workbench.update(cx, |wb, wcx| {
                            wb.preferences_draft.window_opacity = value;
                            wcx.notify();
                        });
                        cx.notify();
                    }
                }
                if let Some((start_mouse, start_offset, travel)) = this.settings_scroll_drag {
                    let maximum = this.scroll_handle.max_offset().y / px(1.0);
                    let next = (start_offset
                        - (ev.position.y / px(1.0) - start_mouse) / travel * maximum)
                        .clamp(-maximum, 0.0);
                    this.scroll_handle
                        .set_offset(point(this.scroll_handle.offset().x, px(next)));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.settings_scroll_drag.take().is_some()
                        || std::mem::take(&mut this.opacity_slider_dragging)
                    {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if std::mem::take(&mut this.opacity_slider_dragging) {
                        cx.notify();
                    }
                }),
            )
            .when(custom_chrome, |el| {
                el.child(create_dialog_titlebar(
                    &ui,
                    to_hsla(accent),
                    category,
                    title,
                    div(),
                ))
            })
            // Server-decorated windows keep their system titlebar and close button;
            // the in-content heading still provides the same themed dialog identity.
            .when(!custom_chrome, |el| {
                el.child(create_dialog_embedded_titlebar(&ui, category, title, div()))
            })
            .child(body)
            .when(custom_chrome, |el| el.child(dialog_border(&ui)))
            .when(!self.is_top_dialog(window, cx), |el| {
                el.child(
                    div()
                        .id("suspended-dialog-shield")
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .on_scroll(cx.listener(|this, _, _, cx| {
                            this.workbench
                                .update(cx, |wb, cx| wb.activate_top_dialog(cx));
                            cx.stop_propagation();
                        }))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation()),
                )
            });
        // Unpadded window root so the resize handle layer's corners cover the
        // transparent shadow margin, not just the inset panel.
        Workbench::window_root_with_inset(content, left, right, top, bottom, &ui)
            .children(resize_handles)
    }
}
