//! 通用对话框窗口：构造、选择弹层、键盘处理（`key.rs`）与渲染（`render.rs`）。

mod key;
mod render;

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
    fn palette_commands(wb: &Workbench, cx: &App) -> Vec<PaletteCommand> {
        let mut commands = Vec::new();
        let submenu_name = |sub| match sub {
            SubMenuId::Recent => "Recent",
            SubMenuId::Log => "Log",
            SubMenuId::Preferences => "Preferences",
            SubMenuId::Zoom => "Zoom",
        };
        for menu in TopMenu::ALL {
            for row in wb.build_top_menu_rows(menu, cx) {
                let TopMenuRow::Item {
                    code,
                    label,
                    shortcut,
                    submenu,
                    disabled,
                    ..
                } = row
                else {
                    continue;
                };
                if let Some(submenu) = submenu {
                    for child in wb.build_submenu_rows(submenu, cx) {
                        if let TopMenuRow::Item {
                            code,
                            label,
                            shortcut,
                            disabled,
                            ..
                        } = child
                        {
                            commands.push(PaletteCommand {
                                title: format!(
                                    "{} / {} / {}",
                                    menu.label_en(),
                                    submenu_name(submenu),
                                    label
                                ),
                                keywords: format!(
                                    "{} {} {} {} {}",
                                    menu.label_en(),
                                    submenu_name(submenu),
                                    label,
                                    i18n(&label),
                                    shortcut
                                ),
                                shortcut: shortcut.to_owned(),
                                code,
                                disabled,
                            });
                        }
                    }
                } else {
                    commands.push(PaletteCommand {
                        title: format!("{} / {}", menu.label_en(), label),
                        keywords: format!(
                            "{} {} {} {}",
                            menu.label_en(),
                            label,
                            i18n(&label),
                            shortcut
                        ),
                        shortcut: shortcut.to_owned(),
                        code,
                        disabled,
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
                let _ = main.update(app, |wb, window, cx| {
                    wb.execute_top_menu_code(code, window, cx)
                });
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
            if wb.draft_state.draft_transport == TransportKind::Local {
                (wb.draft_state.draft_session_host.clone(), String::new())
            } else {
                (
                    wb.default_shell.clone(),
                    wb.draft_state.draft_session_host.clone(),
                )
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
            render_focus: CaretFocus::default(),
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
        !wb.dialog_state.native_confirmation_open
            && wb
                .dialog_state
                .dialog_window
                .as_ref()
                .is_some_and(|(_, handle)| {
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
                wb.lock_state.lock_password.zeroize();
                wb.lock_state.lock_confirm.zeroize();
                wb.lock_state.lock_current.zeroize();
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
            .explorer_picker_rows(cx, &self.folder_picker_folded)
            .len();
        if kind == DialogSelectPopup::TerminalFont {
            self.font_picker_fonts = term_terminal::enumerate_terminal_fonts(window);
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
            self.workbench.read(cx).ssh_explorer_profiles(cx).len()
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
            let still_open = !wb.dialog_state.native_confirmation_open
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
        let focus = CaretFocus::new(&self.focus_handle, window);
        self.render_focus = focus;
        let (ui, m, accent) = {
            let wb = self.workbench.read(cx);
            (wb.theme.ui, wb.theme.metrics, wb.active_accent())
        };
        let title = if self.modal == ActiveModal::NewSession
            && self.workbench.read(cx).draft_state.editing_defaults
        {
            i18n("Default session settings")
        } else if self.modal == ActiveModal::NewSession
            && self
                .workbench
                .read(cx)
                .draft_state
                .saving_as_profile
                .is_some()
        {
            i18n("Save Session As…")
        } else if self.modal == ActiveModal::NewSession
            && self
                .workbench
                .read(cx)
                .draft_state
                .editing_profile_id
                .is_some()
        {
            i18n(match self.workbench.read(cx).draft_state.draft_transport {
                TransportKind::Local => "Local shell",
                TransportKind::Ssh => "SSH connection",
                TransportKind::Telnet => "Telnet connection",
                TransportKind::RawTcp => "TCP connection",
                TransportKind::Serial => "Serial port",
            })
        } else if self.modal == ActiveModal::Tunnels {
            if self.workbench.read(cx).tunnel_editing(cx) {
                i18n("Edit tunnel")
            } else {
                i18n("New tunnel")
            }
        } else if self.modal == ActiveModal::JumpHost
            && self
                .workbench
                .read(cx)
                .draft_state
                .editing_jump_index
                .is_some()
        {
            i18n("Edit jump host")
        } else {
            Workbench::modal_title(self.modal)
        };

        let body: AnyElement = match self.modal {
            ActiveModal::CommandPalette => self
                .render_command_palette_body(focus, cx)
                .into_any_element(),
            ActiveModal::FocusMode => self.render_focus_settings(cx).into_any_element(),
            ActiveModal::NewSession => self.render_new_session_body(focus, cx).into_any_element(),
            ActiveModal::Settings => self
                .render_settings_body(focus, window, cx)
                .into_any_element(),
            ActiveModal::LogSettings => self.render_log_settings_body(focus, cx).into_any_element(),
            ActiveModal::ProxySettings => {
                self.render_global_proxy_body(focus, cx).into_any_element()
            }
            ActiveModal::Tunnels => {
                term_tunnel::render_tunnel_dialog_body(self, cx).into_any_element()
            }
            ActiveModal::Snippets => self
                .render_snippets_dialog_body(focus, cx)
                .into_any_element(),
            ActiveModal::About => self.render_about_dialog_body(&ui, cx).into_any_element(),
            ActiveModal::McpApproval => self.render_mcp_approval_body(&ui, cx).into_any_element(),
            ActiveModal::JumpHost => self
                .render_jump_host_body(focus, &ui, cx)
                .into_any_element(),
        };

        let custom_chrome = Self::uses_custom_chrome(window.window_decorations());
        let category = i18n(match self.modal {
            ActiveModal::NewSession
                if self
                    .workbench
                    .read(cx)
                    .draft_state
                    .editing_profile_id
                    .is_some() =>
            {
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
            .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                if !this.is_top_dialog(window, cx) {
                    this.workbench
                        .update(cx, |wb, cx| wb.activate_top_dialog(cx));
                    cx.stop_propagation();
                    return;
                }
                if ev.button == MouseButton::Left
                    && this.workbench.update(cx, |wb, cx| wb.clear_stale_input(cx))
                {
                    cx.notify();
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
                        if wb.clear_stale_input(wcx) {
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
