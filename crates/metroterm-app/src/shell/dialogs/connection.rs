use super::*;

fn jump_hop_label(hop: &metroterm_session::SshJump) -> String {
    let host = if hop.host.contains(':') {
        format!("[{}]", hop.host)
    } else {
        hop.host.clone()
    };
    format!(
        "{}@{}:{} · {}",
        hop.username,
        host,
        hop.port,
        tr(hop.auth.label())
    )
}

fn ssh_auth_hint(auth: SshAuthPreference) -> &'static str {
    match auth {
        SshAuthPreference::Auto => {
            "Tries agent keys, then a key file, then a password. Methods can be changed after a failed attempt."
        }
        SshAuthPreference::Agent => {
            "Uses SSH agent keys only and does not fall back to a password."
        }
        SshAuthPreference::Password => {
            "Asks for a password when connecting. Saving it stores the secret in the system credential store."
        }
        SshAuthPreference::PrivateKey => {
            "Uses the key file; the passphrase is asked when connecting and is not saved."
        }
        SshAuthPreference::KeyboardInteractive => {
            "Answers server challenge prompts; responses are always masked and never saved."
        }
    }
}

impl MetroDialogWindow {
    fn scan_serial_devices(&mut self, cx: &mut Context<Self>) {
        if self.serial_scanning {
            return;
        }
        self.serial_scanning = true;
        self.serial_scan_message = tr("Scanning...").to_owned();
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async { metroterm_session::serial::available_devices() })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.serial_scanning = false;
                match result {
                    Ok(devices) => {
                        this.serial_scan_message = if devices.is_empty() {
                            tr("No serial devices found; enter a path manually.").to_owned()
                        } else {
                            String::new()
                        };
                        this.serial_devices = devices;
                    }
                    Err(error) => {
                        this.serial_devices.clear();
                        this.serial_scan_message =
                            format!("{}: {error}", tr("Device discovery failed"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Width the Authentication dropdown needs to show its longest option
    /// without clipping: a 12px label plus an 11px description per row.
    pub(in crate::shell) fn auth_popup_text_width(window: &Window) -> Pixels {
        let family = Workbench::ui_font_family(window);
        let measure = |text: &str, size: Pixels| -> f32 {
            let run = gpui::TextRun {
                len: text.len(),
                font: gpui::font(family.clone()),
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            f32::from(
                window
                    .text_system()
                    .shape_line(text.to_owned().into(), size, &[run], None)
                    .width(),
            )
        };
        let label_size = metroterm_ui::ui_text_size(12.0);
        let detail_size = metroterm_ui::ui_text_size(11.0);
        let widest = SshAuthPreference::ALL
            .iter()
            .map(|choice| {
                measure(tr(choice.label()), label_size)
                    + measure(tr(choice.detail()), detail_size)
                    + 10.0
            })
            .fold(0.0_f32, f32::max);
        // Option horizontal padding (10px each side) plus room for the check
        // mark/indicator, the menu border and a little slack.
        px(widest.ceil() + 20.0 + 22.0 + 2.0)
    }

    // Shared compact text-field shell; the workbench retains editing and IME state.
    pub(in crate::shell) fn session_text_field(
        &self,
        id: &'static str,
        field: ActiveTextInput,
        value: String,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        self.session_text_field_with_placeholder(id, field, value, "", ui, cx)
    }

    pub(in crate::shell) fn session_text_field_with_placeholder(
        &self,
        id: &'static str,
        field: ActiveTextInput,
        value: String,
        placeholder: &str,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let wb = self.workbench.read(cx);
        let active = wb.active_input == field;
        create_form_text_input(id, ui, active)
            .when(active, |el| {
                el.child(ime::anchor(cx.entity(), self.focus_handle.clone()))
            })
            .on_click(cx.listener(move |this, _, window, dcx| {
                this.session_popup = None;
                window.focus(&this.focus_handle, dcx);
                this.workbench.update(dcx, |wb, wcx| {
                    wb.commit_number_edit(wcx);
                    wb.active_input = field;
                    wb.edit_field = ActiveTextInput::None;
                    wb.input_caret_on = true;
                    wcx.notify();
                });
            }))
            .child(wb.interactive_edit_value(
                field,
                value.clone(),
                0,
                wb.edit_value_view(
                    field,
                    &value,
                    if value.is_empty() && !active {
                        placeholder
                    } else {
                        &value
                    },
                ),
                self.workbench.clone(),
                self.focus_handle.clone(),
            ))
    }

    /// Editable shell path with an embedded dropdown: typing picks a custom
    /// executable, the trailing chevron lists installed shells. An empty value
    /// uses the login shell.
    fn local_shell_field(
        &self,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let wb = self.workbench.read(cx);
        let open = self.session_popup == Some(SessionPopup::Shell);
        let value = wb.draft_session_host.clone();
        self.session_text_field_with_placeholder(
            "ns-host",
            ActiveTextInput::NewSessionHost,
            value,
            tr("Default shell ($SHELL)"),
            ui,
            cx,
        )
        .child(
            create_input_icon_slot()
                .id("ns-shell-select")
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.session_popup == Some(SessionPopup::Shell) {
                        this.session_popup = None;
                    } else {
                        this.session_popup = Some(SessionPopup::Shell);
                        this.show_select_popup(DialogSelectPopup::Shell, window, cx);
                    }
                    cx.notify();
                    cx.stop_propagation();
                }))
                .child(create_icon(
                    if open {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    },
                    14.0,
                    to_hsla(ui.muted),
                )),
        )
    }

    /// Editable TERM value with an embedded dropdown: typing picks a custom
    /// terminal type, the trailing chevron lists common ones. Empty uses the
    /// built-in `xterm-256color` default.
    fn term_field(
        &self,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let wb = self.workbench.read(cx);
        let open = self.session_popup == Some(SessionPopup::Term);
        let value = wb.draft_session_term.clone();
        self.session_text_field_with_placeholder(
            "ns-term",
            ActiveTextInput::NewSessionTerm,
            value,
            tr("Default (xterm-256color)"),
            ui,
            cx,
        )
        .child(
            create_input_icon_slot()
                .id("ns-term-select")
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.session_popup == Some(SessionPopup::Term) {
                        this.session_popup = None;
                    } else {
                        this.session_popup = Some(SessionPopup::Term);
                        this.show_select_popup(DialogSelectPopup::Term, window, cx);
                    }
                    cx.notify();
                    cx.stop_propagation();
                }))
                .child(create_icon(
                    if open {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    },
                    14.0,
                    to_hsla(ui.muted),
                )),
        )
    }

    /// A dropdown-style field: the selected value plus a short right-aligned
    /// detail. The caller opens the native select popup from the click handler.
    #[allow(clippy::too_many_arguments)]
    fn select_field(
        &self,
        id: &'static str,
        ui: &UiTokens,
        value: &'static str,
        detail: &'static str,
        open: bool,
        bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        create_select_trigger(id, ui, open)
            .relative()
            .child(
                canvas(move |b, _, _| bounds.set(Some(b)), |_, (), _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .on_click(cx.listener(move |this, _, window, dcx| {
                this.toggle_dialog_select(id, window, dcx);
            }))
            .child(create_select_value(tr(value)))
            .when(!detail.is_empty(), |el| {
                el.child(
                    div()
                        .flex_shrink_0()
                        .text_size(metroterm_ui::ui_text_size(11.0))
                        .text_color(to_hsla(ui.muted))
                        .child(tr(detail)),
                )
            })
            .child(create_select_indicator(
                if open {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                },
                14.0,
                to_hsla(ui.muted),
            ))
    }

    /// Open or close the native select popup named by `id`.
    fn toggle_dialog_select(
        &mut self,
        id: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = match id {
            "ns-auth-select" => DialogSelectPopup::AuthMethod,
            "ns-proxy-select" => DialogSelectPopup::ProxyKind,
            "ns-jump-auth-select" => DialogSelectPopup::JumpAuth,
            _ => return,
        };
        let open = match kind {
            DialogSelectPopup::AuthMethod => &mut self.auth_method_select_open,
            DialogSelectPopup::ProxyKind => &mut self.proxy_kind_select_open,
            DialogSelectPopup::JumpAuth => &mut self.jump_auth_select_open,
            _ => unreachable!(),
        };
        *open = !*open;
        if *open {
            self.session_popup = None;
            self.agent_sound_select_open = false;
            self.terminal_colors_select_open = false;
            self.tunnel_session_select_open = false;
            self.jump_profile_select_open = false;
            self.jump_auth_select_open = false;
            let wb = self.workbench.read(cx);
            if kind == DialogSelectPopup::AuthMethod {
                self.auth_method_highlight = SshAuthPreference::ALL
                    .iter()
                    .position(|c| *c == wb.draft_ssh_auth)
                    .unwrap_or(0);
                self.proxy_kind_select_open = false;
            } else if kind == DialogSelectPopup::JumpAuth {
                self.jump_auth_highlight = SshAuthPreference::ALL
                    .iter()
                    .position(|c| *c == wb.jump_auth)
                    .unwrap_or(0);
                self.jump_auth_select_open = true;
            } else {
                self.proxy_kind_highlight = ProxyKind::ALL
                    .iter()
                    .position(|c| *c == wb.draft_proxy_kind)
                    .unwrap_or(0);
                self.auth_method_select_open = false;
            }
            self.show_select_popup(kind, window, cx);
        }
        cx.notify();
    }

    /// Masked password input for the connection form's password authentication.
    fn ssh_password_field(
        &self,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        self.masked_secret_field(
            "ns-password",
            "ns-password-eye",
            ActiveTextInput::NewSessionPassword,
            tr("Asked when connecting"),
            ui,
            cx,
        )
    }

    /// Masked password input for the custom jump-host popup.
    fn jump_password_field(
        &self,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        self.masked_secret_field(
            "ns-jump-password",
            "ns-jump-password-eye",
            ActiveTextInput::JumpHostPassword,
            tr("Asked when connecting"),
            ui,
            cx,
        )
    }

    /// A masked password field with a show/hide eye toggle. The secret lives in
    /// the workbench draft for `field` and is never persisted here.
    fn masked_secret_field(
        &self,
        id: &'static str,
        eye_id: &'static str,
        field: ActiveTextInput,
        placeholder: &'static str,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let wb = self.workbench.read(cx);
        let active = wb.active_input == field;
        let value = wb.ime_text_for(field).unwrap_or("");
        let show = self.ssh_password_visible;
        let (anchor, cursor) = wb.edit_selection(field, value);
        let selection = (anchor != cursor).then(|| {
            (
                masked_offset(value, anchor.min(cursor)),
                masked_offset(value, anchor.max(cursor)),
            )
        });
        let masked_cursor = masked_offset(value, cursor);
        let mask = masked_text(value);
        create_form_text_input(id, ui, active)
            .when(active, |el| {
                el.child(ime::anchor(cx.entity(), self.focus_handle.clone()))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, dcx| {
                    window.focus(&this.focus_handle, dcx);
                    this.workbench.update(dcx, |wb, wcx| {
                        wb.commit_number_edit(wcx);
                        wb.active_input = field;
                        wb.edit_field = ActiveTextInput::None;
                        wb.init_edit_selection();
                        if ev.click_count >= 2 {
                            let len = wb.ime_text_for(field).map_or(0, str::len);
                            wb.edit_anchor = 0;
                            wb.edit_cursor = len;
                        }
                        wb.input_caret_on = true;
                        wcx.notify();
                    });
                    dcx.stop_propagation();
                }),
            )
            .child({
                if show {
                    let text = value.to_owned();
                    wb.interactive_edit_value(
                        field,
                        text.clone(),
                        0,
                        wb.edit_value_view(field, &text, &text),
                        self.workbench.clone(),
                        self.focus_handle.clone(),
                    )
                } else {
                    let content = if mask.is_empty() && !active {
                        div().text_color(to_hsla(ui.placeholder)).child(placeholder)
                    } else {
                        render_form_text(
                            mask,
                            masked_cursor,
                            selection,
                            active && wb.input_caret_on,
                            to_hsla(ui.ink),
                            to_hsla(ui.caret),
                            to_hsla(ui.control_focus),
                        )
                    };
                    wb.interactive_masked_value(
                        field,
                        value,
                        content,
                        self.workbench.clone(),
                        self.focus_handle.clone(),
                    )
                }
                .flex_1()
                .min_w_0()
            })
            .child(
                create_password_eye_slot(eye_id, show, ui).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.ssh_password_visible = !this.ssh_password_visible;
                        cx.notify();
                        cx.stop_propagation();
                    },
                )),
            )
    }

    /// Jump hosts chosen for this SSH session, in connection order. Rows are
    /// draggable to reorder and each can be removed; the input appends a new hop.
    fn render_jump_hosts_section(&self, ui: &UiTokens, cx: &mut Context<Self>) -> gpui::Div {
        let wb = self.workbench.read(cx);
        let hops = wb.draft_ssh_jumps.clone();
        let profile_count = wb
            .explorer
            .profiles
            .iter()
            .filter(|p| p.transport == TransportKind::Ssh)
            .count();
        let error = wb.status_message.starts_with("Invalid SSH jump");
        let count = hops.len();
        let row_bg = to_hsla(ui.control_bg);
        let row_line = to_hsla(ui.control_line);
        let row_ink = to_hsla(ui.ink);
        let row_muted = to_hsla(ui.muted);
        let drag_line = to_hsla(ui.control_focus);
        let ui_tokens = *ui;
        let rows: Vec<AnyElement> = hops
            .iter()
            .enumerate()
            .map(|(index, hop)| {
                let mut row = div()
                    .id(("ns-jump-row", index))
                    .h(px(28.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .bg(row_bg)
                    .border_1()
                    .border_color(row_line)
                    .text_size(metroterm_ui::ui_text_size(12.0))
                    .text_color(row_ink)
                    .cursor_move()
                    .child(
                        div()
                            .w(px(18.0))
                            .flex_shrink_0()
                            .text_color(row_muted)
                            .child((index + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(jump_hop_label(hop)),
                    );
                // Drag to reorder within the list.
                row = row
                    .drag_over::<JumpHopDrag>(move |style, drag, _, _| {
                        if drag.index != index {
                            style.border_color(drag_line)
                        } else {
                            style
                        }
                    })
                    .on_drag(
                        JumpHopDrag {
                            index,
                            label: jump_hop_label(hop),
                            ui: ui_tokens,
                            cursor_offset: point(px(0.0), px(0.0)),
                            origin: gpui::WindowId::from(0),
                        },
                        |info: &JumpHopDrag, offset, window, cx| {
                            let mut preview = info.clone();
                            preview.cursor_offset = offset;
                            preview.origin = window.window_handle().window_id();
                            cx.new(|_| preview)
                        },
                    )
                    .on_drop(cx.listener(move |this, drag: &JumpHopDrag, _, dcx| {
                        dcx.stop_propagation();
                        this.workbench.update(dcx, |wb, wcx| {
                            wb.move_jump_host(drag.index, index);
                            wb.status_message.clear();
                            wcx.notify();
                        });
                    }));
                // Edit button: only custom hops are editable. Hops added from an
                // Explorer SSH profile mirror that profile, so they have none.
                if !hop.from_profile {
                    let edit_id = index;
                    row = row.child(
                        div()
                            .id(("ns-jump-edit", edit_id))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .child(create_icon(IconName::Rename, 12.0, row_muted))
                            .on_click(cx.listener(move |this, _, _, dcx| {
                                this.edit_jump_host(edit_id, dcx);
                            })),
                    );
                }
                // Remove button.
                let remove_id = index;
                row.child(
                    div()
                        .id(("ns-jump-remove", remove_id))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .child(create_icon(IconName::Close, 12.0, row_muted))
                        .on_click(cx.listener(move |this, _, _, dcx| {
                            this.workbench.update(dcx, |wb, wcx| {
                                wb.remove_jump_host(remove_id);
                                wb.status_message.clear();
                                wcx.notify();
                            });
                        })),
                )
                .into_any_element()
            })
            .collect();
        create_form_section()
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .items_end()
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.0))
                        .child(create_form_label(tr("Add SSH jump host"), ui))
                        .child(
                            create_select_trigger(
                                "ns-jump-profile-select",
                                ui,
                                self.jump_profile_select_open,
                            )
                            .relative()
                            .child(
                                canvas(
                                    {
                                        let bounds = self.jump_profile_select_bounds.clone();
                                        move |b, _, _| bounds.set(Some(b))
                                    },
                                    |_, (), _, _| {},
                                )
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                            )
                            .on_click(cx.listener(|this, _, window, dcx| {
                                this.toggle_jump_profile_select(window, dcx);
                            }))
                            .child(create_select_value(tr(if profile_count == 0 {
                                "No SSH profiles in Explorer"
                            } else {
                                "Select SSH jump hosts…"
                            })))
                            .child(create_select_indicator(
                                if self.jump_profile_select_open {
                                    IconName::ChevronUp
                                } else {
                                    IconName::ChevronDown
                                },
                                14.0,
                                to_hsla(ui.muted),
                            )),
                        ))
                    .child(
                        create_dialog_secondary_button("ns-jump-custom", ui)
                            .on_click(cx.listener(|this, _, _, dcx| {
                                this.open_jump_custom(dcx);
                            }))
                            .child(tr("Custom…")),
                    ),
            )
            .child(create_form_hint(
                tr("Tick Explorer SSH profiles in the dropdown to add several hops at once (tick again to remove), or choose Custom… to configure a hop in its own window. Explorer hops mirror their profile and cannot be edited here. Hops connect in order; drag to reorder. Each hop confirms its host key and asks for credentials. Maximum 8."),
                ui,
            ))
            // Chosen hops live in a grouped box below the add controls.
            .child(metroterm_ui::create_settings_fieldset(
                tr("Jump hosts"),
                ui,
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .when(count == 0, |el| {
                        el.child(
                            div()
                                .text_size(metroterm_ui::ui_text_size(11.0))
                                .text_color(to_hsla(ui.muted))
                                .child(tr("No jump hosts; connect directly.")),
                        )
                    })
                    .children(rows),
            ))
            .when(error, |el| {
                el.child(create_form_hint(
                    tr("Invalid SSH jump route"),
                    ui,
                ))
            })
    }

    /// Open the custom jump-host form as its own dialog window. The session
    /// form stays suspended underneath and is restored when this window closes.
    fn open_jump_custom(&mut self, cx: &mut Context<Self>) {
        self.workbench.update(cx, |wb, wcx| {
            // A freshly opened form is always in add mode with no typed secret.
            wb.clear_jump_form();
            wb.status_message.clear();
            wb.open_jump_host_window(wcx);
        });
    }

    /// Open the custom form pre-filled with an existing hop so it can be edited.
    fn edit_jump_host(&mut self, index: usize, cx: &mut Context<Self>) {
        self.workbench.update(cx, |wb, wcx| {
            wb.load_jump_form(index);
            wb.status_message.clear();
            wb.open_jump_host_window(wcx);
        });
    }

    /// Body of the custom jump-host dialog: user/port, host, authentication and
    /// the fields it implies, then Cancel / Add.
    pub(in crate::shell) fn render_jump_host_body(
        &self,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (user, host, port, auth, identity_file, error) = {
            let wb = self.workbench.read(cx);
            (
                wb.jump_user.clone(),
                wb.jump_host.clone(),
                wb.jump_port.clone(),
                wb.jump_auth,
                wb.jump_identity_file.clone(),
                wb.status_message.clone(),
            )
        };
        let label = |text: &'static str| create_form_label(tr(text), ui);
        create_dialog_body()
            .child(
                create_dialog_padded_content()
                    .flex_1()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(label("User"))
                            .child(self.session_text_field(
                                "ns-jump-user",
                                ActiveTextInput::JumpHostUser,
                                user,
                                ui,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(10.0))
                            .items_end()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(label("Host"))
                                    .child(self.session_text_field_with_placeholder(
                                        "ns-jump-host",
                                        ActiveTextInput::JumpHostHost,
                                        host,
                                        "host.example.com",
                                        ui,
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .w(px(96.0))
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(label("Port"))
                                    .child(self.session_text_field_with_placeholder(
                                        "ns-jump-port",
                                        ActiveTextInput::JumpHostPort,
                                        port,
                                        "22",
                                        ui,
                                        cx,
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(label("Authentication"))
                            .child(self.select_field(
                                "ns-jump-auth-select",
                                ui,
                                auth.label(),
                                auth.detail(),
                                self.jump_auth_select_open,
                                self.jump_auth_select_bounds.clone(),
                                cx,
                            ))
                            .when(auth == SshAuthPreference::Password, |el| {
                                el.child(label("Password"))
                                    .child(self.jump_password_field(ui, cx))
                            })
                            .when(
                                matches!(
                                    auth,
                                    SshAuthPreference::Auto | SshAuthPreference::PrivateKey
                                ),
                                |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.0))
                                            .child(label("Private key file"))
                                            .child(self.session_text_field_with_placeholder(
                                                "ns-jump-key-path",
                                                ActiveTextInput::JumpHostIdentityFile,
                                                identity_file,
                                                "~/.ssh/id_ed25519 (optional)",
                                                ui,
                                                cx,
                                            )),
                                    )
                                },
                            ),
                    )
                    .when(!error.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(metroterm_ui::ui_text_size(11.0))
                                .text_color(to_hsla(ui.ink))
                                .child(error),
                        )
                    }),
            )
            .child(
                create_dialog_footer(ui)
                    .child(
                        create_dialog_secondary_button("jump-custom-cancel", ui)
                            .on_click(
                                cx.listener(|this, _, window, dcx| this.close_self(window, dcx)),
                            )
                            .child(tr("Cancel")),
                    )
                    .child(
                        create_dialog_primary_button("jump-custom-add", ui)
                            .on_click(cx.listener(|this, _, window, dcx| {
                                let error = this.workbench.update(dcx, |wb, wcx| {
                                    let error = wb.add_jump_host_from_form();
                                    wb.status_message = error.clone();
                                    wcx.notify();
                                    error
                                });
                                if error.is_empty() {
                                    this.close_self(window, dcx);
                                } else {
                                    dcx.notify();
                                }
                            }))
                            .child(tr(
                                if self.workbench.read(cx).editing_jump_index.is_some() {
                                    "Save"
                                } else {
                                    "Add"
                                },
                            )),
                    ),
            )
    }

    /// Open/close the Explorer SSH-profile picker used to add jump hosts.
    fn toggle_jump_profile_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workbench.read(cx).ssh_explorer_profiles().is_empty() {
            return;
        }
        self.jump_profile_select_open = !self.jump_profile_select_open;
        if self.jump_profile_select_open {
            self.session_popup = None;
            self.agent_sound_select_open = false;
            self.terminal_colors_select_open = false;
            self.tunnel_session_select_open = false;
            self.auth_method_select_open = false;
            self.proxy_kind_select_open = false;
            self.jump_profile_highlight = 0;
            self.show_select_popup(DialogSelectPopup::JumpProfile, window, cx);
        }
        cx.notify();
    }

    /// Rows for the connection form's authentication and proxy-kind dropdowns.
    /// Each row shows the value, a muted detail, and a check for the current one.
    pub(in crate::shell) fn render_auth_proxy_options(
        &self,
        kind: DialogSelectPopup,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let wb = self.workbench.read(cx);
        let detail = |text: &'static str| {
            div()
                .flex_shrink_0()
                .text_size(metroterm_ui::ui_text_size(11.0))
                .text_color(to_hsla(ui.muted))
                .child(tr(text))
        };
        match kind {
            DialogSelectPopup::AuthMethod => {
                let selected = wb.draft_ssh_auth;
                let highlighted = self.auth_method_highlight;
                SshAuthPreference::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(i, choice)| {
                        create_select_option(
                            ("native-auth-method-option", i),
                            ui,
                            choice == selected || i == highlighted,
                        )
                        .on_click(cx.listener(move |dlg, _, _, dcx| {
                            dlg.auth_method_select_open = false;
                            dlg.workbench.update(dcx, |wb, wcx| {
                                wb.set_draft_ssh_auth(choice);
                                wcx.notify();
                            });
                            dcx.notify();
                            dcx.stop_propagation();
                        }))
                        .child(create_select_value(tr(choice.label())))
                        .child(detail(choice.detail()))
                        .when(choice == selected, |el| el.child("✓"))
                        .into_any_element()
                    })
                    .collect()
            }
            DialogSelectPopup::ProxyKind => {
                let selected = wb.draft_proxy_kind;
                let highlighted = self.proxy_kind_highlight;
                ProxyKind::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(i, choice)| {
                        create_select_option(
                            ("native-proxy-kind-option", i),
                            ui,
                            choice == selected || i == highlighted,
                        )
                        .on_click(cx.listener(move |dlg, _, _, dcx| {
                            dlg.proxy_kind_select_open = false;
                            dlg.workbench.update(dcx, |wb, wcx| {
                                wb.commit_number_edit(wcx);
                                wb.set_draft_proxy_kind(choice);
                                wcx.notify();
                            });
                            dcx.notify();
                            dcx.stop_propagation();
                        }))
                        .child(create_select_value(tr(choice.label())))
                        .child(detail(choice.detail()))
                        .when(choice == selected, |el| el.child("✓"))
                        .into_any_element()
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// Proxy host/port/credentials form shared by the SSH and Telnet/RawTcp
    /// "via proxy" variants of the new-session dialog.
    fn render_proxy_credentials_fields(
        &self,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let wb = self.workbench.read(cx);
        let proxy_host = wb.draft_proxy_host.clone();
        let proxy_username = wb.draft_proxy_username.clone();
        let proxy_port = wb.draft_proxy_port;
        let proxy_remember = wb.draft_session_proxy_remember;
        let proxy_testing = self.proxy_testing;
        let proxy_test_message = self.proxy_test_message.clone();
        let invalid_proxy = wb.status_message == "Proxy host cannot be empty";
        let active = wb.active_input;
        create_form_section()
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .items_start()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(create_form_label(tr("Proxy host"), ui))
                            .child(self.session_text_field(
                                "ns-proxy-host",
                                ActiveTextInput::NewSessionProxyHost,
                                proxy_host.clone(),
                                ui,
                                cx,
                            ))
                            .when(invalid_proxy, |el| {
                                el.child(create_form_hint(tr("Proxy host cannot be empty"), ui))
                            }),
                    )
                    .child(
                        div()
                            .w(px(120.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(create_form_label(tr("Proxy port"), ui))
                            .child(self.render_dialog_number_input(
                                "ns-proxy-port",
                                120.0,
                                METRO_COMPACT_FORM_HEIGHT,
                                proxy_port.to_string(),
                                None,
                                proxy_port <= 1,
                                proxy_port == u16::MAX,
                                active == ActiveTextInput::NumberField("ns-proxy-port"),
                                ui,
                                |wb, delta, wcx| {
                                    wb.draft_proxy_port = (i32::from(wb.draft_proxy_port) + delta)
                                        .clamp(1, 65535)
                                        as u16;
                                    wcx.notify();
                                },
                                cx,
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .items_start()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(create_form_label(tr("Proxy username (optional)"), ui))
                            .child(self.session_text_field(
                                "ns-proxy-user",
                                ActiveTextInput::NewSessionProxyUser,
                                proxy_username.clone(),
                                ui,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(create_form_label(tr("Proxy password (optional)"), ui))
                            .child(self.proxy_test_password_field(ui, cx)),
                    ),
            )
            .child(
                create_checkbox(
                    "ns-remember-proxy-password",
                    proxy_remember,
                    tr("Remember password (stored securely)"),
                    ui,
                )
                .on_click(cx.listener(|this, _, _, dcx| {
                    this.workbench.update(dcx, |wb, wcx| {
                        wb.draft_session_proxy_remember = !wb.draft_session_proxy_remember;
                        wcx.notify();
                    });
                })),
            )
            .child(
                create_dialog_secondary_button("ns-proxy-test", ui)
                    .on_click(cx.listener(|this, _, _, cx| this.test_proxy(cx)))
                    .child(tr(if proxy_testing {
                        "Testing..."
                    } else {
                        "Test proxy"
                    })),
            )
            .when(!proxy_test_message.is_empty(), |el| {
                el.child(create_form_hint(proxy_test_message.clone(), ui))
            })
    }

    pub(in crate::shell) fn render_new_session_body(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let wb = self.workbench.read(cx);
        let ui = wb.theme.ui;
        let tk = wb.draft_transport;
        let editing = wb.editing_profile_id.is_some()
            || wb.editing_defaults
            || wb.saving_as_profile.is_some();
        let editing_defaults = wb.editing_defaults;
        let invalid_name = wb.status_message == "会话名称不能为空";
        let folder_label = if wb.draft_parent_folder.is_some() {
            wb.explorer
                .folder_chain(wb.draft_parent_folder.as_deref())
                .join(" › ")
        } else {
            tr("Top level").to_owned()
        };
        let draft_name = wb.draft_session_name.clone();
        let draft_host = wb.draft_session_host.clone();
        let draft_user = wb.draft_session_user.clone();
        let draft_identity_file = wb.draft_identity_file.clone();
        let draft_default_shell = wb.draft_default_shell.clone();
        let draft_default_ssh_port = wb.draft_default_ssh_port;
        let draft_port = wb.draft_session_port;
        let draft_local_echo = wb.draft_local_echo;
        let draft_sftp_enabled = wb.draft_sftp_enabled;
        let draft_ssh_auth = wb.draft_ssh_auth;
        let proxy_kind = wb.draft_proxy_kind;
        let proxy_testing = self.proxy_testing;
        let proxy_test_message = self.proxy_test_message.clone();
        let validation_error = if wb.status_message.starts_with("Invalid session:")
            || wb.status_message.starts_with("Invalid SSH jump route:")
        {
            Some(wb.status_message.clone())
        } else {
            None
        };
        let serial = wb.draft_serial.clone();
        let serial_devices = self.serial_devices.clone();
        let serial_scan_message = self.serial_scan_message.clone();
        let serial_scanning = self.serial_scanning;
        let active = wb.active_input;
        let draft_folder = wb.draft_parent_folder.clone();
        let shell_probe = self.session_shell_bounds.clone();
        let term_probe = self.session_term_bounds.clone();
        let folder_probe = self.session_folder_bounds.clone();
        let popup = self.session_popup;
        div().relative().flex_1().min_h_0().flex().flex_col()
            .child(div().flex_1().min_h_0().flex().flex_col()
            .child(create_dialog_content()
                .child(create_dialog_scroll_content("new-session-scroll")
                    .when(editing_defaults, |el| el.child(create_form_hint(tr("Defaults prefill new sessions; host and username may be left blank. The template never stores passwords."), &ui)))
                    .track_scroll(&self.scroll_handle)
                    .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| {
                        this.dismiss_dialog_select_popups(cx);
                    }))
                    .child(create_segmented_group(&ui).children([
                        TransportKind::Ssh, TransportKind::Telnet, TransportKind::RawTcp, TransportKind::Serial, TransportKind::Local
                    ].into_iter().enumerate().map(|(i, choice)| {
                        create_segmented_option(("new-sess-tk", i), tk == choice, true, &ui)
                            .on_click(cx.listener(move |this, _, _, dcx| {
                                this.session_popup = None;
                                this.workbench.update(dcx, |wb, wcx| {
                                    wb.commit_number_edit(wcx);
                                    if wb.draft_transport != choice {
                                        if wb.draft_transport == TransportKind::Local { this.session_local_shell = wb.draft_session_host.clone(); if wb.editing_defaults { wb.draft_default_shell = wb.draft_session_host.clone(); } }
                                        else { this.session_remote_host = wb.draft_session_host.clone(); }
                                        wb.draft_session_host = if choice == TransportKind::Local { if wb.editing_defaults { wb.draft_default_shell.clone() } else { this.session_local_shell.clone() } } else { this.session_remote_host.clone() };
                                        if wb.editing_defaults && wb.draft_transport == TransportKind::Ssh { wb.draft_default_ssh_port = wb.draft_session_port; }
                                        if choice == TransportKind::Ssh { wb.draft_session_port = if wb.editing_defaults { wb.draft_default_ssh_port } else { wb.default_ssh_port }; }
                                        if choice == TransportKind::Telnet { wb.draft_session_port = 23; }
                                        wb.draft_transport = choice;
                                        if choice != TransportKind::Ssh {
                                            // SSH-only drafts must not leak into another transport.
                                            wb.draft_ssh_password.zeroize();
                                            wb.draft_ssh_jumps.clear();
                                            if wb.draft_proxy_kind == ProxyKind::JumpHost {
                                                wb.draft_proxy_kind = ProxyKind::None;
                                            }
                                        }
                                        wb.active_input = ActiveTextInput::None;
                                        wb.edit_field = ActiveTextInput::None;
                                    }
                                    wcx.notify();
                                });
                            })).child(choice.badge())
                    })))
                    .child(create_form_section().child(create_form_label(tr("Label"), &ui))
                        .child(self.session_text_field("ns-name", ActiveTextInput::NewSessionName, draft_name.clone(), &ui, cx)))
                    .child(create_form_section()
                        .child(div().flex().gap(px(10.0)).items_start()
                            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.0))
                                .child(create_form_label(tr(match tk {
                                    TransportKind::Local => "Shell", TransportKind::Serial => "Device", _ => "Host",
                                }), &ui))
                                .child(div().relative().flex().flex_1().min_w_0()
                                    .when(tk == TransportKind::Local, |el| el.child(canvas(move |bounds, _, _| shell_probe.set(Some(bounds)), |_, (), _, _| {}).absolute().top_0().left_0().size_full()))
                                    .child(if tk == TransportKind::Local {
                                        self.local_shell_field(&ui, cx)
                                    } else {
                                        self.session_text_field("ns-host", ActiveTextInput::NewSessionHost, draft_host.clone(), &ui, cx)
                                    }.flex_1())))
                            .when(matches!(tk, TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp), |el| el.child(
                                div().w(px(120.0)).flex().flex_col().gap(px(4.0))
                                    .child(create_form_label(tr("Port"), &ui))
                                    .child(self.render_dialog_number_input("ns-port", 120.0, METRO_COMPACT_FORM_HEIGHT,
                                        draft_port.to_string(), None, draft_port <= 1, draft_port == u16::MAX,
                                        active == ActiveTextInput::NumberField("ns-port"), &ui,
                                        |wb, delta, wcx| { wb.draft_session_port = (i32::from(wb.draft_session_port)+delta).clamp(1, i32::from(u16::MAX)) as u16; wcx.notify(); }, cx))))
                        )
                        .when(tk == TransportKind::Local, |el| el.child(create_form_hint(tr("Leave blank to use the default shell; enter a path or choose an installed shell."), &ui))))
                    .when(matches!(tk, TransportKind::Local | TransportKind::Ssh | TransportKind::Telnet), |el| el.child(create_form_section()
                        .child(create_form_label(tr("TERM"), &ui))
                        .child(div().relative().flex().items_center()
                            .child(canvas(move |bounds, _, _| term_probe.set(Some(bounds)), |_, (), _, _| {}).absolute().top_0().left_0().size_full())
                            .child(self.term_field(&ui, cx).flex_1()))
                        .child(create_form_hint(tr("Terminal type passed as TERM; leave blank for xterm-256color. Type a value or choose one."), &ui))))
                    .when(tk == TransportKind::Serial, |el| el.child(create_form_section()
                        .child(create_dialog_secondary_button("ns-scan-serial", &ui)
                            .on_click(cx.listener(|this, _, _, cx| this.scan_serial_devices(cx)))
                            .child(tr(if serial_scanning { "Scanning..." } else { "Discover serial devices" })))
                        .when(!serial_scan_message.is_empty(), |el| el.child(create_form_hint(serial_scan_message, &ui)))
                        .children(serial_devices.into_iter().take(32).enumerate().map(|(i, device)| {
                            let chosen = device.clone();
                            create_segmented_option(("ns-device", i), draft_host == device, true, &ui)
                                .on_click(cx.listener(move |this, _, _, dcx| this.workbench.update(dcx, |wb, wcx| { wb.draft_session_host = chosen.clone(); wcx.notify(); })))
                                .child(device)
                        }))))
                    .when(tk == TransportKind::Serial, |el| el.child(create_form_section()
                        .child(create_form_label(tr("Baud rate"), &ui))
                        .child(self.render_dialog_number_input("ns-baud", 120.0, METRO_COMPACT_FORM_HEIGHT,
                            serial.baud_rate.to_string(), None, serial.baud_rate <= 1, serial.baud_rate >= 4_000_000,
                            active == ActiveTextInput::NumberField("ns-baud"), &ui,
                            |wb, delta, wcx| { wb.draft_serial.baud_rate = (i64::from(wb.draft_serial.baud_rate) + i64::from(delta) * 1200).clamp(1, 4_000_000) as u32; wcx.notify(); }, cx))))
                    .when(tk == TransportKind::Serial, |el| el.child(create_form_section()
                        .child(create_form_label(tr("Data bits"), &ui))
                        .child(create_segmented_group(&ui).children([
                            (SerialDataBits::Five, "5"), (SerialDataBits::Six, "6"), (SerialDataBits::Seven, "7"), (SerialDataBits::Eight, "8"),
                        ].into_iter().enumerate().map(|(i, (choice, label))| create_segmented_option(("ns-bits", i), serial.data_bits == choice, true, &ui)
                            .on_click(cx.listener(move |this, _, _, dcx| this.workbench.update(dcx, |wb, wcx| { wb.draft_serial.data_bits = choice; wcx.notify(); }))).child(label))))))
                    .when(tk == TransportKind::Serial, |el| el.child(create_form_section()
                        .child(create_form_label(tr("Parity"), &ui))
                        .child(create_segmented_group(&ui).children([
                            (SerialParity::None, "None"), (SerialParity::Odd, "Odd"), (SerialParity::Even, "Even"),
                        ].into_iter().enumerate().map(|(i, (choice, label))| create_segmented_option(("ns-parity", i), serial.parity == choice, true, &ui)
                            .on_click(cx.listener(move |this, _, _, dcx| this.workbench.update(dcx, |wb, wcx| { wb.draft_serial.parity = choice; wcx.notify(); }))).child(tr(label)))))))
                    .when(tk == TransportKind::Serial, |el| el.child(create_form_section()
                        .child(create_form_label(tr("Stop bits"), &ui))
                        .child(create_segmented_group(&ui).children([
                            (SerialStopBits::One, "1"), (SerialStopBits::Two, "2"),
                        ].into_iter().enumerate().map(|(i, (choice, label))| create_segmented_option(("ns-stop", i), serial.stop_bits == choice, true, &ui)
                            .on_click(cx.listener(move |this, _, _, dcx| this.workbench.update(dcx, |wb, wcx| { wb.draft_serial.stop_bits = choice; wcx.notify(); }))).child(label))))))
                    .when(tk == TransportKind::Serial, |el| el.child(create_form_section()
                        .child(create_form_label(tr("Flow control"), &ui))
                        .child(create_segmented_group(&ui).children([
                            (SerialFlowControl::None, "None"), (SerialFlowControl::Software, "Software"), (SerialFlowControl::Hardware, "Hardware"),
                        ].into_iter().enumerate().map(|(i, (choice, label))| create_segmented_option(("ns-flow", i), serial.flow_control == choice, true, &ui)
                            .on_click(cx.listener(move |this, _, _, dcx| this.workbench.update(dcx, |wb, wcx| { wb.draft_serial.flow_control = choice; wcx.notify(); }))).child(tr(label)))))))
                    .when(!matches!(tk, TransportKind::Local), |el| el.child(create_form_section()
                        .child(div().flex().gap(px(10.0)).items_start()
                            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.0))
                                .child(create_form_label(tr("Username"), &ui))
                                .child(self.session_text_field("ns-user", ActiveTextInput::NewSessionUser, draft_user.clone(), &ui, cx)))
                            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.0))
                                .child(create_form_label(tr("Authentication"), &ui))
                                .child(self.select_field(
                                    "ns-auth-select",
                                    &ui,
                                    draft_ssh_auth.label(),
                                    draft_ssh_auth.detail(),
                                    self.auth_method_select_open,
                                    self.auth_method_select_bounds.clone(),
                                    cx,
                                ))))
                        .when(draft_ssh_auth == SshAuthPreference::Password, |el| el
                            .child(create_form_label(tr("Password"), &ui))
                            .child(self.ssh_password_field(&ui, cx)))
                        .when(matches!(draft_ssh_auth, SshAuthPreference::Auto | SshAuthPreference::PrivateKey), |el| el
                            .child(create_form_label(tr("Private key file"), &ui))
                            .child(self.session_text_field_with_placeholder(
                                "ns-key-path",
                                ActiveTextInput::NewSessionIdentityFile,
                                draft_identity_file,
                                "~/.ssh/id_ed25519 (optional)",
                                &ui,
                                cx,
                            )))
                        .child(create_form_hint(tr(ssh_auth_hint(draft_ssh_auth)), &ui))))
                    .when(tk == TransportKind::Ssh, |el| el
                        .child(create_form_section()
                            .child(create_form_label(tr("Proxy"), &ui))
                            .child(self.select_field(
                                "ns-proxy-select",
                                &ui,
                                proxy_kind.label(),
                                proxy_kind.detail(),
                                self.proxy_kind_select_open,
                                self.proxy_kind_select_bounds.clone(),
                                cx,
                            ))
                            .child(create_form_hint(tr(match proxy_kind {
                                ProxyKind::Global => "Global proxy credentials are read from the system credential store. Credentials are plaintext to the proxy; destination DNS is resolved there.",
                                ProxyKind::JumpHost => "Each hop is an SSH session: it confirms its host key and asks for credentials. Hops connect in order.",
                                _ => "Proxy password is requested per connection and is not saved. Credentials are plaintext to the proxy; destination DNS is resolved there.",
                            }), &ui))))
                    .when(tk == TransportKind::Ssh && proxy_kind == ProxyKind::JumpHost, |el| el
                        .child(self.render_jump_hosts_section(&ui, cx)))
                    .when(tk == TransportKind::Ssh && matches!(proxy_kind, ProxyKind::Socks5 | ProxyKind::HttpConnect), |el| el
                        .child(self.render_proxy_credentials_fields(&ui, cx)))
                    .when(tk == TransportKind::Ssh && proxy_kind == ProxyKind::Global, |el| el
                        .child(create_form_section()
                            .child(create_dialog_secondary_button("ns-proxy-test", &ui)
                                .on_click(cx.listener(|this, _, _, cx| this.test_proxy(cx)))
                                .child(tr(if proxy_testing { "Testing..." } else { "Test proxy" })))
                            .when(!proxy_test_message.is_empty(), |el| el.child(create_form_hint(proxy_test_message.clone(), &ui)))))
                    .when(matches!(tk, TransportKind::Telnet | TransportKind::RawTcp), |el| el.child(create_form_section()
                        .child(create_form_label(tr("Proxy"), &ui))
                        .child(create_segmented_group(&ui).children([
                            (ProxyKind::None, "None"), (ProxyKind::Global, "Global"), (ProxyKind::Socks5, "SOCKS5"), (ProxyKind::HttpConnect, "HTTP CONNECT"),
                        ].into_iter().enumerate().map(|(i, (choice, label))| create_segmented_option(("ns-proxy-kind", i), proxy_kind == choice, true, &ui)
                            .on_click(cx.listener(move |this, _, _, dcx| this.workbench.update(dcx, |wb, wcx| {
                                wb.commit_number_edit(wcx);
                                wb.set_draft_proxy_kind(choice);
                                wcx.notify();
                            }))).child(label))))
                        .child(create_form_hint(tr(if proxy_kind == ProxyKind::Global { "Global proxy credentials are read from the system credential store. Credentials are plaintext to the proxy; destination DNS is resolved there." } else { "Proxy password is requested per connection and is not saved. Credentials are plaintext to the proxy; destination DNS is resolved there." }), &ui))))
                    .when(matches!(tk, TransportKind::Telnet | TransportKind::RawTcp) && matches!(proxy_kind, ProxyKind::Socks5 | ProxyKind::HttpConnect), |el| el
                        .child(self.render_proxy_credentials_fields(&ui, cx)))
                    .when(matches!(tk, TransportKind::Telnet | TransportKind::RawTcp) && proxy_kind == ProxyKind::Global, |el| el
                        .child(create_form_section()
                            .child(create_dialog_secondary_button("ns-proxy-test", &ui)
                                .on_click(cx.listener(|this, _, _, cx| this.test_proxy(cx)))
                                .child(tr(if proxy_testing { "Testing..." } else { "Test proxy" })))
                            .when(!proxy_test_message.is_empty(), |el| el.child(create_form_hint(proxy_test_message.clone(), &ui)))))
                    .when(editing_defaults && tk != TransportKind::Local, |el| el.child(create_form_section()
                        .child(create_form_label(tr("Default local shell"), &ui))
                        .child(self.session_text_field("ns-default-shell", ActiveTextInput::NewSessionDefaultShell, draft_default_shell, &ui, cx))))
                    .when(editing_defaults && tk != TransportKind::Ssh, |el| el.child(create_form_section()
                        .child(create_form_label(tr("Default SSH port"), &ui))
                        .child(self.render_dialog_number_input("ns-default-ssh-port", 96.0, METRO_COMPACT_FORM_HEIGHT,
                            draft_default_ssh_port.to_string(), None, draft_default_ssh_port <= 1, draft_default_ssh_port == u16::MAX,
                            active == ActiveTextInput::NumberField("ns-default-ssh-port"), &ui,
                            |wb, delta, wcx| { wb.draft_default_ssh_port = (i32::from(wb.draft_default_ssh_port) + delta).clamp(1, 65535) as u16; wcx.notify(); }, cx))))
                    .when(matches!(tk, TransportKind::RawTcp | TransportKind::Telnet | TransportKind::Serial), |el| el.child(
                        create_checkbox("ns-local-echo", draft_local_echo, tr("Local echo"), &ui)
                            .on_click(cx.listener(|this, _, _, dcx| {
                                this.workbench.update(dcx, |wb, wcx| { wb.draft_local_echo = !wb.draft_local_echo; wcx.notify(); });
                            }))))
                    .when(tk == TransportKind::Ssh, |el| el.child(
                        create_checkbox("ns-sftp-enabled", draft_sftp_enabled, tr("Enable SFTP file browser"), &ui)
                            .on_click(cx.listener(|this, _, _, dcx| {
                                this.workbench.update(dcx, |wb, wcx| { wb.draft_sftp_enabled = !wb.draft_sftp_enabled; wcx.notify(); });
                            }))))
                    .child(create_form_section().child(create_form_label(tr("Folder"), &ui))
                        .child(create_select_trigger("ns-folder-select", &ui, popup == Some(SessionPopup::Folder)).relative().h(px(METRO_COMPACT_FORM_HEIGHT))
                            .child(canvas(move |bounds, _, _| folder_probe.set(Some(bounds)), |_, (), _, _| {}).absolute().top_0().left_0().size_full())
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.session_popup == Some(SessionPopup::Folder) { this.session_popup = None; cx.notify(); }
                                else { this.open_folder_picker(window, cx); }
                            }))
                            .child(div().flex().flex_1().min_w_0().items_center().gap(px(METRO_INPUT_ICON_GAP))
                                .child(create_icon(if draft_folder.is_some() { IconName::Folder } else { IconName::Home }, 14.0, to_hsla(ui.muted)).flex_shrink_0())
                                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().child(folder_label)))
                            .child(create_select_indicator(IconName::ChevronDown, 14.0, to_hsla(ui.muted)))))
                    .child(create_form_preview(&ui).child(create_form_hint(tr(match tk {
                        TransportKind::Local => "Opens a shell on this machine in a native pseudo terminal.",
                        TransportKind::Ssh => "SSH uses agent, password, private key or keyboard-interactive. Connect directly, through a proxy, or via SSH jump hosts.",
                        TransportKind::Serial => "Serial devices may require operating system permissions. Device discovery can be incomplete; paths can be entered manually.",
                        TransportKind::RawTcp => "TCP connects directly or through a SOCKS5 or HTTP CONNECT proxy.",
                        TransportKind::Telnet => "Telnet is unencrypted. Server echo suppresses local echo. SOCKS5 and HTTP CONNECT proxies are available.",
                    }), &ui)))
                    .when(invalid_name, |el| el.child(create_form_hint(tr("Session name cannot be empty"), &ui)))
                    .when_some(validation_error, |el, error| el.child(create_form_hint(tr(&error).to_owned(), &ui))))
                .child(self.render_dialog_scrollbar(&ui, cx)))
            .child(create_dialog_footer(&ui)
                .child(create_dialog_secondary_button("ns-cancel", &ui).on_click(cx.listener(|this, _, window, dcx| this.close_self(window, dcx))).child(tr("Cancel")))
                .child(create_dialog_primary_button("ns-create", &ui).on_click(cx.listener(|this, _, _, dcx| {
                    this.workbench.update(dcx, |wb, wcx| { wb.commit_number_edit(wcx); wb.submit_new_session_draft(wcx); });
                })).child(tr(if editing { "Save" } else { "Save and connect" }))
                    .child(create_icon(IconName::ArrowRight, 14.0, to_hsla(ui.primary_button_ink)))))
            )
    }
}

impl Workbench {
    /// Select an SSH authentication method, clearing inputs that no longer apply.
    pub(in crate::shell) fn set_draft_ssh_auth(&mut self, choice: SshAuthPreference) {
        if self.draft_ssh_auth == choice {
            return;
        }
        self.draft_ssh_auth = choice;
        if choice != SshAuthPreference::Password {
            self.draft_ssh_password.zeroize();
            self.draft_ssh_remember_password = false;
        }
        if !matches!(
            choice,
            SshAuthPreference::Auto | SshAuthPreference::PrivateKey
        ) {
            self.draft_identity_file.clear();
        }
        if self.active_input == ActiveTextInput::NewSessionPassword {
            self.active_input = ActiveTextInput::None;
            self.edit_field = ActiveTextInput::None;
        }
    }

    /// Validate the whole jump route against the target (duplicates, cycles,
    /// length) and return the session's error message on failure.
    fn validate_draft_jumps(&self) -> Result<(), String> {
        metroterm_session::ssh_jump::validate(
            &self.draft_ssh_jumps,
            &self.draft_session_host,
            self.draft_session_port,
        )
        .map_err(|error| format!("Invalid SSH jump route: {error}"))
    }

    /// Reject a hop that duplicates an existing hop or the target endpoint.
    fn jump_endpoint_conflict(
        &self,
        host: &str,
        port: u16,
        extra: Option<&metroterm_session::SshJump>,
    ) -> bool {
        let mut seen = std::collections::HashSet::new();
        let (th, tp) = (self.draft_session_host.trim(), self.draft_session_port);
        if !th.is_empty() && tp != 0 {
            seen.insert((th.to_ascii_lowercase(), tp));
        }
        let check = |hop: &metroterm_session::SshJump,
                     seen: &mut std::collections::HashSet<(String, u16)>| {
            seen.insert((hop.host.trim().to_ascii_lowercase(), hop.port))
        };
        for hop in &self.draft_ssh_jumps {
            if !check(hop, &mut seen) {
                return true;
            }
        }
        if let Some(hop) = extra
            && !check(hop, &mut seen)
        {
            return true;
        }
        // The candidate itself, when it is not already in the list.
        extra.is_none() && !seen.insert((host.trim().to_ascii_lowercase(), port))
    }

    /// Append a fully-configured hop. Rejects duplicates and an over-long route.
    /// Returns empty on success, otherwise an error.
    pub(in crate::shell) fn append_jump_hop(&mut self, hop: metroterm_session::SshJump) -> String {
        if self.draft_ssh_jumps.len() >= 8 {
            return "Invalid SSH jump route: SSH jump route exceeds eight hops".into();
        }
        if hop.host.trim().is_empty() || hop.port == 0 || hop.username.trim().is_empty() {
            return "Invalid SSH jump route: SSH jump must be user@host:port".into();
        }
        if self.jump_endpoint_conflict(&hop.host, hop.port, Some(&hop)) {
            return "Invalid SSH jump route: SSH jump route contains a repeated endpoint".into();
        }
        self.draft_ssh_jumps.push(hop);
        String::new()
    }

    /// SSH profiles configured in the Explorer that can be used as jump hosts.
    /// The session being edited/created is excluded so it cannot hop through
    /// itself.
    #[must_use]
    pub(in crate::shell) fn ssh_explorer_profiles(&self) -> Vec<ConnectionProfile> {
        let self_id = self
            .editing_profile_id
            .as_deref()
            .or_else(|| self.saving_as_profile.as_ref().map(|p| p.id.as_str()));
        self.explorer
            .profiles
            .iter()
            .filter(|p| p.transport == TransportKind::Ssh)
            .filter(|p| self_id != Some(p.id.as_str()))
            .cloned()
            .collect()
    }

    /// Append an SSH profile from the Explorer as a jump hop, reusing its host,
    /// port, username, auth preference, key path and remember flag.
    pub(in crate::shell) fn add_jump_host_from_profile(
        &mut self,
        profile: &ConnectionProfile,
    ) -> String {
        if profile.transport != TransportKind::Ssh {
            return "Invalid SSH jump route: only SSH profiles can be jump hosts".into();
        }
        let hop = metroterm_session::SshJump {
            host: profile.host.trim().to_owned(),
            port: if profile.port == 0 { 22 } else { profile.port },
            username: if profile.username.trim().is_empty() {
                self.draft_session_user.trim().to_owned()
            } else {
                profile.username.trim().to_owned()
            },
            auth: profile.ssh_auth,
            identity_file: profile.ssh_identity_file.clone(),
            remember_password: profile.ssh_remember_password,
            from_profile: true,
        };
        self.append_jump_hop(hop)
    }

    /// Whether this Explorer profile is already present as a profile-sourced hop.
    #[must_use]
    pub(in crate::shell) fn jump_profile_added(&self, profile: &ConnectionProfile) -> bool {
        let host = profile.host.trim();
        let port = if profile.port == 0 { 22 } else { profile.port };
        let username = if profile.username.trim().is_empty() {
            self.draft_session_user.trim()
        } else {
            profile.username.trim()
        };
        self.draft_ssh_jumps.iter().any(|hop| {
            hop.from_profile
                && hop.port == port
                && hop.host.eq_ignore_ascii_case(host)
                && hop.username == username
        })
    }

    /// Toggle an Explorer profile hop: remove it when already present, otherwise
    /// append it. Returns an error (empty on success) so the menu can surface
    /// duplicate/limit failures without closing.
    pub(in crate::shell) fn toggle_jump_host_from_profile(
        &mut self,
        profile: &ConnectionProfile,
    ) -> String {
        let host = profile.host.trim();
        let port = if profile.port == 0 { 22 } else { profile.port };
        let username = if profile.username.trim().is_empty() {
            self.draft_session_user.trim().to_owned()
        } else {
            profile.username.trim().to_owned()
        };
        if let Some(index) = self.draft_ssh_jumps.iter().position(|hop| {
            hop.from_profile
                && hop.port == port
                && hop.host.eq_ignore_ascii_case(host)
                && hop.username == username
        }) {
            self.remove_jump_host(index);
            self.status_message.clear();
            return String::new();
        }
        self.add_jump_host_from_profile(profile)
    }

    /// Validate and append the custom jump-host form. Returns an error or empty.
    /// When a hop is being edited (`editing_jump_index`), the form replaces that
    /// hop in place instead of appending a new one.
    pub(in crate::shell) fn add_jump_host_from_form(&mut self) -> String {
        let user = self.jump_user.trim().to_owned();
        let host = self.jump_host.trim().to_owned();
        let port = self.jump_port.trim().to_owned();
        if user.is_empty() || host.is_empty() || port.is_empty() {
            return "Invalid SSH jump route: SSH jump must be user@host:port".into();
        }
        let Ok(port) = port.parse::<u16>() else {
            return "Invalid SSH jump route: SSH jump port is invalid".into();
        };
        let hop = metroterm_session::SshJump {
            host,
            port,
            username: user,
            auth: self.jump_auth,
            identity_file: (matches!(
                self.jump_auth,
                SshAuthPreference::Auto | SshAuthPreference::PrivateKey
            ) && !self.jump_identity_file.trim().is_empty())
            .then(|| self.jump_identity_file.trim().to_owned()),
            remember_password: self.jump_remember_password
                && self.jump_auth == SshAuthPreference::Password,
            from_profile: false,
        };
        let error = if let Some(index) = self.editing_jump_index.take() {
            self.replace_jump_hop(index, hop)
        } else {
            self.append_jump_hop(hop)
        };
        if error.is_empty() {
            self.clear_jump_form();
        }
        error
    }

    /// Replace the hop at `index` with an edited hop. Rejects duplicates against
    /// the other hops and the target endpoint; keeps the typed password bound to
    /// the new endpoint when one was entered.
    fn replace_jump_hop(&mut self, index: usize, hop: metroterm_session::SshJump) -> String {
        if index >= self.draft_ssh_jumps.len() {
            return "Invalid SSH jump route: SSH jump route changed".into();
        }
        if hop.host.trim().is_empty() || hop.port == 0 || hop.username.trim().is_empty() {
            return "Invalid SSH jump route: SSH jump must be user@host:port".into();
        }
        let old = self.draft_ssh_jumps[index].clone();
        if self.jump_endpoint_conflict(&hop.host, hop.port, Some(&hop)) {
            return "Invalid SSH jump route: SSH jump route contains a repeated endpoint".into();
        }
        // Drop any password typed for the old endpoint unless the endpoint is unchanged.
        let endpoint_changed = old.port != hop.port
            || !old.host.eq_ignore_ascii_case(&hop.host)
            || old.username != hop.username;
        if endpoint_changed || hop.auth != SshAuthPreference::Password {
            self.draft_jump_passwords.retain(|entry| {
                !(entry.port == old.port
                    && entry.host.eq_ignore_ascii_case(&old.host)
                    && entry.username == old.username)
            });
        }
        if hop.auth == SshAuthPreference::Password && !self.jump_password.is_empty() {
            self.draft_jump_passwords.retain(|entry| {
                !(entry.port == hop.port
                    && entry.host.eq_ignore_ascii_case(&hop.host)
                    && entry.username == hop.username)
            });
            self.draft_jump_passwords
                .push(metroterm_session::SshJumpPassword {
                    host: hop.host.clone(),
                    port: hop.port,
                    username: hop.username.clone(),
                    password: Zeroizing::new(self.jump_password.to_string()),
                });
        }
        self.draft_ssh_jumps[index] = hop;
        String::new()
    }

    /// Reset the custom hop form and leave edit mode.
    pub(in crate::shell) fn clear_jump_form(&mut self) {
        self.editing_jump_index = None;
        self.jump_user.clear();
        self.jump_host.clear();
        self.jump_port = "22".into();
        self.jump_auth = SshAuthPreference::Auto;
        self.jump_identity_file.clear();
        self.jump_password.zeroize();
        self.jump_remember_password = false;
    }

    /// Load an existing custom hop into the form so the dialog edits it in place.
    /// Hops added from an Explorer SSH profile mirror that profile and are not
    /// editable here, so they are ignored.
    pub(in crate::shell) fn load_jump_form(&mut self, index: usize) {
        let Some(hop) = self.draft_ssh_jumps.get(index).cloned() else {
            return;
        };
        if hop.from_profile {
            return;
        }
        self.editing_jump_index = Some(index);
        self.jump_user = hop.username;
        self.jump_host = hop.host;
        self.jump_port = hop.port.to_string();
        self.jump_auth = hop.auth;
        self.jump_identity_file = hop.identity_file.unwrap_or_default();
        self.jump_remember_password = hop.remember_password;
        self.jump_password.zeroize();
    }

    /// Move a jump host from one position to another, keeping connection order.
    pub(in crate::shell) fn move_jump_host(&mut self, from: usize, to: usize) {
        if from >= self.draft_ssh_jumps.len() || to >= self.draft_ssh_jumps.len() || from == to {
            return;
        }
        let hop = self.draft_ssh_jumps.remove(from);
        self.draft_ssh_jumps.insert(to, hop);
    }

    /// Remove one jump host by index and drop any typed password bound to it.
    pub(in crate::shell) fn remove_jump_host(&mut self, index: usize) {
        if index < self.draft_ssh_jumps.len() {
            let hop = self.draft_ssh_jumps.remove(index);
            self.draft_jump_passwords.retain(|entry| {
                !(entry.port == hop.port
                    && entry.host.eq_ignore_ascii_case(&hop.host)
                    && entry.username == hop.username)
            });
        }
    }

    pub(in crate::shell) fn reset_session_draft(&mut self) {
        self.global_proxy_save_seq = self.global_proxy_save_seq.wrapping_add(1);
        self.global_proxy_saving = false;
        self.draft_session_name = tr("New session").to_owned();
        self.draft_session_host.clear();
        self.draft_session_term.clear();
        self.draft_session_user = std::env::var("USER").unwrap_or_default();
        self.draft_ssh_jumps.clear();
        self.draft_jump_passwords.clear();
        self.draft_identity_file.clear();
        self.draft_ssh_password.zeroize();
        self.draft_ssh_remember_password = false;
        self.jump_user = std::env::var("USER").unwrap_or_default();
        self.jump_host.clear();
        self.jump_port = "22".into();
        self.jump_password.zeroize();
        self.draft_default_shell = self.default_shell.clone();
        self.draft_default_ssh_port = self.default_ssh_port;
        self.draft_session_port = self.default_ssh_port;
        self.draft_local_echo = false;
        self.draft_sftp_enabled = true;
        self.draft_serial = SerialSettings::default();
        self.draft_proxy_kind = ProxyKind::None;
        self.draft_proxy_host.clear();
        self.draft_proxy_username.clear();
        self.proxy_test_password.zeroize();
        self.draft_session_proxy_remember = false;
        self.draft_session_proxy_credential_id = None;
        self.session_proxy_save_seq = self.session_proxy_save_seq.wrapping_add(1);
        self.draft_proxy_port = 1080;
        self.draft_ssh_auth = SshAuthPreference::Auto;
        self.draft_transport = TransportKind::Ssh;
        if let Some(default) = self.default_session.clone() {
            self.populate_session_draft(&default);
            self.draft_parent_folder = None;
        }
    }

    pub(in crate::shell) fn open_save_session_as(&mut self, cx: &mut Context<Self>) {
        if self.lock_view.is_some() {
            return;
        }
        let Some(profile) = self
            .tabs
            .get(self.active_tab_idx)
            .map(|tab| tab.profile.clone())
        else {
            return;
        };
        self.reset_session_draft();
        self.editing_profile_id = None;
        self.editing_defaults = false;
        self.populate_session_draft(&profile);
        self.draft_session_name = format!("{} {}", profile.name, tr("Copy"));
        self.saving_as_profile = Some(profile);
        self.status_message.clear();
        self.open_modal_window(ActiveModal::NewSession, cx);
    }

    pub(in crate::shell) fn open_default_session_settings(&mut self, cx: &mut Context<Self>) {
        self.reset_session_draft();
        self.editing_profile_id = None;
        self.editing_defaults = true;
        self.status_message.clear();
        self.open_modal_window(ActiveModal::NewSession, cx);
    }

    /// Open the custom jump-host form as its own dialog, suspending the session
    /// form underneath. Called from the session form's "Custom…" button.
    pub(in crate::shell) fn open_jump_host_window(&mut self, cx: &mut Context<Self>) {
        if self.layout.active_modal == Some(ActiveModal::JumpHost) {
            self.activate_top_dialog(cx);
            return;
        }
        self.open_modal_window(ActiveModal::JumpHost, cx);
    }

    pub(in crate::shell) fn submit_new_session_draft(&mut self, cx: &mut Context<Self>) {
        let name = self.draft_session_name.trim().to_owned();
        if name.is_empty() {
            self.status_message = "会话名称不能为空".into();
            cx.notify();
            return;
        }
        let invalid = match self.draft_transport {
            TransportKind::Ssh
                if !self.editing_defaults && self.draft_session_host.trim().is_empty() =>
            {
                Some("Invalid session: SSH host is required")
            }
            TransportKind::Ssh
                if !self.editing_defaults && self.draft_session_user.trim().is_empty() =>
            {
                Some("Invalid session: SSH username is required")
            }
            TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp
                if !self.editing_defaults && self.draft_session_host.trim().is_empty() =>
            {
                Some("Invalid session: host is required")
            }
            TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp
                if self.draft_session_port == 0 =>
            {
                Some("Invalid session: port must be nonzero")
            }
            TransportKind::Serial
                if !self.editing_defaults && self.draft_session_host.trim().is_empty() =>
            {
                Some("Invalid session: serial device is required")
            }
            TransportKind::Serial
                if self.draft_serial.baud_rate == 0 || self.draft_serial.baud_rate > 4_000_000 =>
            {
                Some("Invalid session: baud rate must be 1 to 4000000")
            }
            _ => None,
        };
        if let Some(error) = invalid {
            self.status_message = error.into();
            cx.notify();
            return;
        }
        if matches!(
            self.draft_transport,
            TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp
        ) && matches!(
            self.draft_proxy_kind,
            ProxyKind::Socks5 | ProxyKind::HttpConnect
        ) && self.draft_proxy_port == 0
        {
            self.status_message = "Invalid session: proxy port must be nonzero".into();
            cx.notify();
            return;
        }
        let proxy = if matches!(
            self.draft_transport,
            TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp
        ) {
            match self.draft_proxy_kind {
                ProxyKind::None | ProxyKind::Global | ProxyKind::JumpHost => ProxySpec::None,
                ProxyKind::Socks5 | ProxyKind::HttpConnect
                    if self.draft_proxy_host.trim().is_empty() =>
                {
                    self.status_message = "Proxy host cannot be empty".into();
                    cx.notify();
                    return;
                }
                ProxyKind::Socks5 => ProxySpec::Socks5 {
                    host: self.draft_proxy_host.trim().to_owned(),
                    port: self.draft_proxy_port,
                },
                ProxyKind::HttpConnect => ProxySpec::HttpConnect {
                    host: self.draft_proxy_host.trim().to_owned(),
                    port: self.draft_proxy_port,
                },
            }
        } else {
            ProxySpec::None
        };
        if self.draft_proxy_kind != ProxyKind::Global {
            let user = self.draft_proxy_username.trim();
            let user = (!user.is_empty() && proxy != ProxySpec::None).then_some(user);
            if let Err(error) = metroterm_session::proxy::validate_settings(&proxy, user) {
                self.status_message = format!("Invalid session: {error}");
                cx.notify();
                return;
            }
        }
        if self.draft_transport != TransportKind::Local
            && self.draft_session_host.chars().any(char::is_control)
        {
            self.status_message =
                "Invalid session: host or device contains control characters".into();
            cx.notify();
            return;
        }
        if matches!(
            self.draft_transport,
            TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp
        ) && self
            .draft_session_host
            .trim()
            .chars()
            .any(char::is_whitespace)
        {
            self.status_message = "Invalid session: host contains whitespace".into();
            cx.notify();
            return;
        }
        if !matches!(self.draft_transport, TransportKind::Local)
            && self.draft_session_user.chars().any(char::is_control)
        {
            self.status_message = "Invalid session: username contains control characters".into();
            cx.notify();
            return;
        }
        if self.draft_session_term.chars().any(char::is_control) {
            self.status_message = "Invalid session: TERM contains control characters".into();
            cx.notify();
            return;
        }
        if (self.draft_transport == TransportKind::Ssh || self.editing_defaults)
            && self.draft_identity_file.chars().any(char::is_control)
        {
            self.status_message =
                "Invalid session: private key path contains control characters".into();
            cx.notify();
            return;
        }
        if self.editing_defaults
            && (self.draft_default_ssh_port == 0
                || self.draft_default_shell.chars().any(char::is_control))
        {
            self.status_message = "Invalid session: default SSH port or shell is invalid".into();
            cx.notify();
            return;
        }
        let ssh_jumps = if self.draft_transport == TransportKind::Ssh
            && self.draft_proxy_kind == ProxyKind::JumpHost
        {
            if let Err(error) = self.validate_draft_jumps() {
                self.status_message = error;
                cx.notify();
                return;
            }
            self.draft_ssh_jumps.clone()
        } else {
            Vec::new()
        };
        let editing = self.editing_profile_id.clone();
        let previous = editing
            .as_ref()
            .and_then(|id| self.explorer.profiles.iter().find(|p| &p.id == id))
            .cloned();
        if editing.is_some() && previous.is_none() {
            self.status_message = "会话配置不存在".into();
            cx.notify();
            return;
        }
        let local = self.draft_transport == TransportKind::Local;
        let mut profile = ConnectionProfile {
            id: previous
                .as_ref()
                .map_or_else(|| self.explorer.fresh_id("conn-custom"), |p| p.id.clone()),
            name,
            folder_id: self
                .draft_parent_folder
                .clone()
                .filter(|id| self.explorer.folders.iter().any(|f| &f.id == id)),
            transport: self.draft_transport,
            host: if local {
                "localhost".into()
            } else {
                self.draft_session_host.trim().to_owned()
            },
            port: match self.draft_transport {
                TransportKind::Local => 0,
                TransportKind::Serial => previous
                    .as_ref()
                    .filter(|p| p.transport == TransportKind::Serial)
                    .map_or(0, |p| p.port),
                _ => self.draft_session_port,
            },
            username: self.draft_session_user.trim().to_owned(),
            shell: if local && !self.draft_session_host.trim().is_empty() {
                Some(self.draft_session_host.trim().to_owned())
            } else {
                None
            },
            term: {
                let term = self.draft_session_term.trim();
                (!term.is_empty()).then(|| term.to_owned())
            },
            initial_cwd: previous
                .as_ref()
                .or(self.saving_as_profile.as_ref())
                .filter(|p| p.transport == self.draft_transport)
                .and_then(|p| p.initial_cwd.clone())
                .or_else(|| {
                    if local {
                        ConnectionProfile::local_default().initial_cwd
                    } else {
                        None
                    }
                }),
            proxy,
            proxy_username: if matches!(
                self.draft_proxy_kind,
                ProxyKind::Socks5 | ProxyKind::HttpConnect
            ) && !self.draft_proxy_username.trim().is_empty()
            {
                Some(self.draft_proxy_username.trim().to_owned())
            } else {
                None
            },
            use_global_proxy: self.draft_proxy_kind == ProxyKind::Global
                && matches!(
                    self.draft_transport,
                    TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp
                ),
            proxy_remember_password: matches!(
                self.draft_proxy_kind,
                ProxyKind::Socks5 | ProxyKind::HttpConnect
            ) && self.draft_session_proxy_remember,
            proxy_credential_id: matches!(
                self.draft_proxy_kind,
                ProxyKind::Socks5 | ProxyKind::HttpConnect
            )
            .then(|| self.draft_session_proxy_credential_id.clone())
            .flatten(),
            global_proxy_credential_id: None,
            favorite: previous.as_ref().is_some_and(|p| p.favorite),
            local_echo: self.draft_local_echo,
            sftp_enabled: self.draft_sftp_enabled,
            ssh_auth: self.draft_ssh_auth,
            ssh_identity_file: if (!matches!(self.draft_transport, TransportKind::Local)
                || self.editing_defaults)
                && !self.draft_identity_file.trim().is_empty()
            {
                Some(self.draft_identity_file.trim().to_owned())
            } else {
                None
            },
            ssh_jumps,
            ssh_remember_password: self.draft_ssh_remember_password
                && self.draft_ssh_auth == SshAuthPreference::Password
                && self.draft_transport == TransportKind::Ssh,
            serial: self.draft_serial.clone(),
        };
        // The draft password is consumed only for a new, immediately connecting
        // SSH session; a Save-As copy or an edit never carries it forward.
        let initial_password = if self.draft_transport == TransportKind::Ssh
            && self.draft_ssh_auth == SshAuthPreference::Password
            && self.saving_as_profile.is_none()
            && !self.draft_ssh_password.is_empty()
        {
            Some(Zeroizing::new(self.draft_ssh_password.to_string()))
        } else {
            None
        };
        // Ephemeral hop passwords follow the same rule: used only for a new
        // session that connects immediately, then dropped.
        let jump_passwords =
            if self.draft_transport == TransportKind::Ssh && self.saving_as_profile.is_none() {
                std::mem::take(&mut self.draft_jump_passwords)
            } else {
                self.draft_jump_passwords.clear();
                Vec::new()
            };
        self.draft_ssh_password.zeroize();

        // Opt-in per-session proxy password storage. When the checkbox is on and a
        // password was typed, persist it in the OS credential store first; only then
        // save/spawn, so the profile never references a slot that was not written.
        let proxy_password = std::mem::take(&mut *self.proxy_test_password);
        if profile.proxy_remember_password
            && !proxy_password.is_empty()
            && matches!(
                self.draft_proxy_kind,
                ProxyKind::Socks5 | ProxyKind::HttpConnect
            )
        {
            let Some(username) = profile.proxy_username.clone() else {
                self.status_message =
                    tr("Proxy username is required when a password is supplied.").to_owned();
                cx.notify();
                return;
            };
            let spec = profile.proxy.clone();
            self.session_proxy_save_seq = self.session_proxy_save_seq.wrapping_add(1);
            let seq = self.session_proxy_save_seq;
            self.status_message = tr("Saving password to system credential store...").to_owned();
            cx.notify();
            let mut profile = profile;
            let editing_defaults = self.editing_defaults;
            let previous = previous.clone();
            cx.spawn(async move |weak, cx| {
                let save_spec = spec.clone();
                let save_user = username.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        metroterm_session::proxy::save_session_password(
                            &save_spec,
                            &save_user,
                            Zeroizing::new(proxy_password),
                        )
                    })
                    .await;
                let _ = weak.update(cx, |wb, wcx| {
                    if wb.session_proxy_save_seq != seq
                        || wb.layout.active_modal != Some(ActiveModal::NewSession)
                    {
                        return;
                    }
                    match result {
                        Ok(id) => {
                            profile.proxy_credential_id = Some(id);
                            profile.proxy_remember_password = true;
                            wb.finish_session_draft(
                                profile,
                                initial_password,
                                jump_passwords,
                                editing_defaults,
                                previous,
                                wcx,
                            );
                        }
                        Err(_) => {
                            wb.status_message = tr(
                                "Could not save the password in the system credential store; settings were not saved.",
                            )
                            .to_owned();
                            wcx.notify();
                        }
                    }
                });
            })
            .detach();
            return;
        }
        // No stored password: drop any stale reference so a removed password is not
        // silently read back from the credential store on the next connection. If the
        // profile previously stored one, best-effort delete that slot off-thread.
        if !profile.proxy_remember_password {
            profile.proxy_credential_id = None;
            if let Some(old) = previous.as_ref() {
                if let (Some(id), Some(username)) =
                    (old.proxy_credential_id.clone(), old.proxy_username.clone())
                {
                    if old.proxy != ProxySpec::None {
                        let spec = old.proxy.clone();
                        cx.background_executor()
                            .spawn(async move {
                                let _ = metroterm_session::proxy::delete_session_password(
                                    &spec, &username, &id,
                                );
                            })
                            .detach();
                    }
                }
            }
        }
        self.finish_session_draft(
            profile,
            initial_password,
            jump_passwords,
            self.editing_defaults,
            previous,
            cx,
        );
        cx.notify();
    }

    fn finish_session_draft(
        &mut self,
        profile: ConnectionProfile,
        initial_password: Option<Zeroizing<String>>,
        jump_passwords: Vec<metroterm_session::SshJumpPassword>,
        editing_defaults: bool,
        previous: Option<ConnectionProfile>,
        cx: &mut Context<Self>,
    ) {
        if editing_defaults {
            let mut template = profile;
            template.id = "default-session-template".into();
            template.folder_id = None;
            template.favorite = false;
            self.default_ssh_port = if self.draft_transport == TransportKind::Ssh {
                self.draft_session_port
            } else {
                self.draft_default_ssh_port
            };
            self.default_shell = if self.draft_transport == TransportKind::Local {
                self.draft_session_host.trim().to_owned()
            } else {
                self.draft_default_shell.trim().to_owned()
            };
            self.default_session = Some(template);
            self.close_modal_window(cx);
            self.status_message =
                tr("Default session settings saved; running sessions are unchanged.").to_owned();
            self.persist_workspaces();
        } else if let Some(old) = previous {
            if let Some(existing) = self
                .explorer
                .profiles
                .iter_mut()
                .find(|p| p.id == profile.id)
            {
                *existing = profile.clone();
            }
            self.set_profile_on_open_tabs(&profile, Some(&old.name), cx);
            self.close_modal_window(cx);
            self.status_message = "会话属性已保存；已运行的终端不受影响".into();
            self.persist_workspaces();
        } else {
            let save_only = self.saving_as_profile.is_some();
            self.explorer.add_profile(profile.clone());
            if let Some(id) = profile.folder_id.as_ref() {
                if let Some(folder) = self.explorer.folders.iter_mut().find(|f| &f.id == id) {
                    folder.collapsed = false;
                }
            }
            self.close_modal_window(cx);
            if save_only {
                self.status_message =
                    tr("Session copy saved; running sessions are unchanged.").to_owned();
            } else {
                self.spawn_tab_from_profile_with_credentials(
                    profile,
                    initial_password,
                    jump_passwords,
                    cx,
                );
            }
            self.persist_workspaces();
        }
        cx.notify();
    }
}
