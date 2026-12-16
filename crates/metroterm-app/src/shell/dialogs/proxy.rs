use super::*;
#[cfg(test)]
use crate::shell::settings::settings_button_probe;

/// Parse the global dialog's test target without issuing an HTTP request: testing
/// opens only a proxy tunnel, so no response or remote identity is asserted.
fn parse_global_proxy_test_target(input: &str) -> Result<(String, u16), &'static str> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Enter a valid HTTP or HTTPS test target.");
    }
    let value = if input.contains("://") {
        input.to_owned()
    } else {
        format!("https://{input}")
    };
    let url = url::Url::parse(&value).map_err(|_| "Enter a valid HTTP or HTTPS test target.")?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Enter a valid HTTP or HTTPS test target.");
    }
    let host = url
        .host_str()
        .ok_or("Enter a valid HTTP or HTTPS test target.")?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let port = url
        .port_or_known_default()
        .filter(|p| *p != 0)
        .ok_or("Enter a valid HTTP or HTTPS test target.")?;
    Ok((host, port))
}

impl MetroDialogWindow {
    pub(in crate::shell) fn test_proxy(&mut self, cx: &mut Context<Self>) {
        if self.proxy_testing {
            return;
        }
        self.workbench
            .update(cx, |wb, wcx| wb.commit_number_edit(wcx));
        let wb = self.workbench.read(cx);
        let spec = match wb.draft_proxy_kind {
            ProxyKind::Global => {
                if wb.global_proxy == ProxySpec::None {
                    self.proxy_test_message = tr("Global proxy is not configured.").to_owned();
                    cx.notify();
                    return;
                }
                wb.global_proxy.clone()
            }
            ProxyKind::None | ProxyKind::JumpHost => {
                self.proxy_test_message = tr("Choose a proxy first.").to_owned();
                cx.notify();
                return;
            }
            ProxyKind::Socks5 => ProxySpec::Socks5 {
                host: wb.draft_proxy_host.trim().to_owned(),
                port: wb.draft_proxy_port,
            },
            ProxyKind::HttpConnect => ProxySpec::HttpConnect {
                host: wb.draft_proxy_host.trim().to_owned(),
                port: wb.draft_proxy_port,
            },
        };
        let proxy_username = if wb.draft_proxy_kind == ProxyKind::Global {
            wb.global_proxy_username.as_deref().unwrap_or("")
        } else {
            wb.draft_proxy_username.trim()
        };
        let tested_username = proxy_username.to_owned();
        let is_global_dialog = self.modal == ActiveModal::ProxySettings;
        // A stored credential is used only for the global dialog, or for the session
        // form when the same endpoint/user is unchanged and no fresh password is typed.
        let stored_credential = (wb.draft_proxy_kind == ProxyKind::Global
            || (is_global_dialog
                && spec == wb.global_proxy
                && wb.global_proxy_username.as_deref() == Some(tested_username.as_str())
                && wb.proxy_test_password.is_empty()))
        .then(|| wb.global_proxy_credential_id.clone())
        .flatten();
        let session_stored_credential = (!is_global_dialog
            && wb.draft_proxy_kind != ProxyKind::Global
            && wb.draft_session_proxy_remember
            && wb.proxy_test_password.is_empty()
            && wb.draft_proxy_username.trim() == tested_username)
            .then(|| wb.draft_session_proxy_credential_id.clone())
            .flatten();
        let tested_global_target = wb.global_proxy_test_target.clone();
        let target_host = wb.draft_session_host.trim().to_owned();
        let target_port = wb.draft_session_port;
        let tested_jumps = wb.draft_ssh_jumps.clone();
        let (host, port) = if is_global_dialog {
            match parse_global_proxy_test_target(&tested_global_target) {
                Ok(target) => target,
                Err(error) => {
                    self.proxy_test_message = tr(error).to_owned();
                    cx.notify();
                    return;
                }
            }
        } else if wb.draft_transport == TransportKind::Ssh {
            tested_jumps
                .first()
                .map(|j| (j.host.clone(), j.port))
                .unwrap_or((target_host.clone(), target_port))
        } else {
            (target_host.clone(), target_port)
        };
        if is_global_dialog && tested_username.is_empty() && !wb.proxy_test_password.is_empty() {
            self.proxy_test_message =
                tr("Proxy username is required when a password is supplied.").to_owned();
            cx.notify();
            return;
        }
        let credentials = if tested_username.is_empty()
            || stored_credential.is_some()
            || session_stored_credential.is_some()
        {
            if !is_global_dialog {
                self.workbench
                    .update(cx, |wb, _| wb.proxy_test_password.zeroize());
            }
            None
        } else {
            let password = self.workbench.update(cx, |wb, _| {
                if is_global_dialog {
                    wb.proxy_test_password.to_string()
                } else {
                    std::mem::take(&mut *wb.proxy_test_password)
                }
            });
            Some(metroterm_session::proxy::ProxyCredentials::new(
                tested_username.clone(),
                password,
            ))
        };
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.proxy_test_cancel = Some(cancelled.clone());
        self.proxy_testing = true;
        self.proxy_test_message = tr("Testing proxy connection...").to_owned();
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let test_spec = spec.clone();
            let test_host = host.clone();
            let test_username = tested_username.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let stored = stored_credential.map(|id| metroterm_session::proxy::read_global_password(&test_spec, &test_username, &id)
                        .map(|secret| metroterm_session::proxy::ProxyCredentials::from_secret(test_username.clone(), secret))).transpose().map_err(|e| e.to_string())?;
                    let stored = match stored {
                        Some(creds) => Some(creds),
                        None => session_stored_credential.map(|id| metroterm_session::proxy::read_session_password(&test_spec, &test_username, &id)
                            .map(|secret| metroterm_session::proxy::ProxyCredentials::from_secret(test_username.clone(), secret))).transpose().map_err(|e| e.to_string())?,
                    };
                    metroterm_session::proxy::connect(
                        &test_spec, &test_host, port, stored.as_ref().or(credentials.as_ref()), &cancelled,
                    )
                    .map(|_| ())
                    .map_err(|e| e.to_string())
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.proxy_testing = false;
                this.proxy_test_cancel = None;
                let wb = this.workbench.read(cx);
                let current = match (&spec, wb.draft_proxy_kind) {
                    (ProxySpec::Socks5 { host, port }, ProxyKind::Socks5)
                    | (ProxySpec::HttpConnect { host, port }, ProxyKind::HttpConnect) => {
                        *host == wb.draft_proxy_host.trim() && *port == wb.draft_proxy_port
                    }
                    (_, ProxyKind::Global) => wb.global_proxy == spec,
                    _ => false,
                } && if is_global_dialog {
                    tested_global_target == wb.global_proxy_test_target
                } else if wb.draft_proxy_kind == ProxyKind::JumpHost {
                    target_host == wb.draft_session_host.trim()
                        && target_port == wb.draft_session_port
                        && tested_jumps == wb.draft_ssh_jumps
                } else {
                    target_host == wb.draft_session_host.trim()
                        && target_port == wb.draft_session_port
                }
                    && tested_username
                        == if wb.draft_proxy_kind == ProxyKind::Global {
                            wb.global_proxy_username.as_deref().unwrap_or("")
                        } else {
                            wb.draft_proxy_username.trim()
                        };
                this.proxy_test_message = if !current {
                    tr("Settings changed; test again.").to_owned()
                } else {
                    match result {
                        Ok(()) => tr("Proxy tunnel opened to the first hop or target; endpoint identity was not verified.")
                            .to_owned(),
                        Err(error) => format!("{}: {error}", tr("Proxy test failed")),
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::shell) fn proxy_test_password_field(
        &self,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let wb = self.workbench.read(cx);
        let active = wb.active_input == ActiveTextInput::ProxyTestPassword;
        // One visibility flag serves both the session form and the global proxy dialog.
        let show = self.proxy_password_visible;
        let mask = masked_text(&wb.proxy_test_password);
        let (anchor, cursor) =
            wb.edit_selection(ActiveTextInput::ProxyTestPassword, &wb.proxy_test_password);
        let masked_selection = (anchor != cursor).then(|| {
            (
                masked_offset(&wb.proxy_test_password, anchor.min(cursor)),
                masked_offset(&wb.proxy_test_password, anchor.max(cursor)),
            )
        });
        let masked_cursor = masked_offset(&wb.proxy_test_password, cursor);
        create_form_text_input("ns-proxy-test-password", ui, active)
            .when(active, |el| {
                el.child(ime::anchor(cx.entity(), self.focus_handle.clone()))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, dcx| {
                    window.focus(&this.focus_handle, dcx);
                    this.workbench.update(dcx, |wb, wcx| {
                        wb.commit_number_edit(wcx);
                        wb.active_input = ActiveTextInput::ProxyTestPassword;
                        wb.edit_field = ActiveTextInput::None;
                        wb.init_edit_selection();
                        if ev.click_count >= 2 {
                            wb.edit_anchor = 0;
                            wb.edit_cursor = wb.proxy_test_password.len();
                        }
                        wb.input_caret_on = true;
                        wcx.notify();
                    });
                    dcx.stop_propagation();
                }),
            )
            .child({
                if show {
                    let text = wb.proxy_test_password.to_string();
                    wb.interactive_edit_value(
                        ActiveTextInput::ProxyTestPassword,
                        text.clone(),
                        0,
                        wb.edit_value_view(ActiveTextInput::ProxyTestPassword, &text, &text),
                        self.workbench.clone(),
                        self.focus_handle.clone(),
                    )
                } else {
                    let content = if mask.is_empty() && !active && !show {
                        div()
                            .text_color(to_hsla(ui.placeholder))
                            .child(tr("Temporary test password"))
                    } else {
                        render_form_text(
                            mask,
                            masked_cursor,
                            masked_selection,
                            active && wb.input_caret_on,
                            to_hsla(ui.ink),
                            to_hsla(ui.caret),
                            to_hsla(ui.control_focus),
                        )
                    };
                    wb.interactive_masked_value(
                        ActiveTextInput::ProxyTestPassword,
                        &wb.proxy_test_password,
                        content,
                        self.workbench.clone(),
                        self.focus_handle.clone(),
                    )
                }
                .flex_1()
                .min_w_0()
            })
            .child(
                create_input_icon_slot()
                    .id("ns-proxy-password-eye")
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.proxy_password_visible = !this.proxy_password_visible;
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .child(create_icon(
                        if show {
                            IconName::Eye
                        } else {
                            IconName::EyeOff
                        },
                        14.0,
                        to_hsla(if show { ui.ink } else { ui.muted }),
                    )),
            )
    }

    pub(in crate::shell) fn render_global_proxy_body(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let wb = self.workbench.read(cx);
        let ui = wb.theme.ui;
        let kind = wb.draft_proxy_kind;
        let host = wb.draft_proxy_host.clone();
        let username = wb.draft_proxy_username.clone();
        let port = wb.draft_proxy_port;
        let target = wb.global_proxy_test_target.clone();
        let remember = wb.draft_proxy_remember_password;
        let active = wb.active_input;
        let invalid = wb.status_message == "Proxy host cannot be empty";
        let validation_error =
            (!wb.status_message.is_empty() && !invalid).then(|| wb.status_message.clone());
        let saving = wb.global_proxy_saving;
        let testing = self.proxy_testing;
        let test_message = self.proxy_test_message.clone();
        #[cfg(test)]
        let cancel_probe = self.preferences_cancel_bounds.clone();
        #[cfg(test)]
        let save_probe = self.preferences_save_bounds.clone();
        let section = || create_form_section().min_w_0();
        let label = |text: &'static str| create_form_label(tr(text).to_uppercase(), &ui);
        create_dialog_body()
            .child(create_dialog_content().child(create_dialog_scroll_content("global-proxy-scroll")
                .track_scroll(&self.scroll_handle)
                .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| this.dismiss_dialog_select_popups(cx)))
                .child(create_segmented_group(&ui).children([
                    (ProxyKind::None, "No proxy"), (ProxyKind::Socks5, "SOCKS5"), (ProxyKind::HttpConnect, "HTTP CONNECT"),
                ].into_iter().enumerate().map(|(i, (choice, label))| create_segmented_option(("global-proxy-kind", i), kind == choice, true, &ui)
                    .on_click(cx.listener(move |this, _, _, dcx| this.workbench.update(dcx, |wb, wcx| {
                        wb.commit_number_edit(wcx);
                        if wb.draft_proxy_kind != choice { wb.draft_proxy_port = if choice == ProxyKind::HttpConnect { 8080 } else { 1080 }; }
                        wb.draft_proxy_kind = choice;
                        wb.active_input = ActiveTextInput::None;
                        wb.edit_field = ActiveTextInput::None;
                        wb.status_message.clear(); wcx.notify();
                    }))).child(tr(label).to_uppercase()))))
                .when(kind == ProxyKind::None, |el| el.child(create_form_hint(
                    tr("No global proxy is configured. Sessions set to use the global proxy cannot connect until one is configured."), &ui)))
                .when(kind != ProxyKind::None, |el| el
                .child(div().w_full().flex().gap(px(12.0)).items_start()
                    .child(section().flex_1().child(label("Proxy host"))
                        .child(self.session_text_field_with_placeholder("global-proxy-host", ActiveTextInput::NewSessionProxyHost, host, "127.0.0.1", &ui, cx))
                        .when(invalid, |el| el.child(create_form_hint(tr("Proxy host cannot be empty"), &ui))))
                    .child(section().w(px(120.0)).child(label("Port"))
                        .child(self.render_dialog_number_input("ns-proxy-port", 120.0, METRO_COMPACT_FORM_HEIGHT,
                            port.to_string(), None, port <= 1, port == u16::MAX,
                            active == ActiveTextInput::NumberField("ns-proxy-port"), &ui,
                            |wb, delta, wcx| { wb.draft_proxy_port = (i32::from(wb.draft_proxy_port)+delta).clamp(1, 65535) as u16; wcx.notify(); }, cx))))
                .child(div().w_full().flex().gap(px(12.0)).items_start()
                    .child(section().flex_1().child(label("User (optional)"))
                        .child(self.session_text_field("global-proxy-user", ActiveTextInput::NewSessionProxyUser, username, &ui, cx)))
                    .child(section().flex_1().child(label("Password"))
                        .child(self.proxy_test_password_field(&ui, cx))))
                .child(create_checkbox("global-proxy-remember", remember, tr("Remember password (stored securely)"), &ui)
                    .when(saving, |el| el.opacity(0.5))
                    .on_click(cx.listener(|this, _, _, dcx| this.workbench.update(dcx, |wb, wcx| {
                        if !wb.global_proxy_saving {
                            wb.draft_proxy_remember_password = !wb.draft_proxy_remember_password; wcx.notify();
                        }
                    }))))
                .child(div().w_full().flex().gap(px(12.0)).items_end()
                    .child(section().flex_1().child(label("Test target"))
                        .child(self.session_text_field("global-proxy-target", ActiveTextInput::GlobalProxyTestTarget, target, &ui, cx)))
                    .child(create_dialog_secondary_button("global-proxy-test", &ui).w(px(120.0))
                        .when(kind == ProxyKind::None || testing, |el| el.opacity(0.5))
                        .when(kind != ProxyKind::None && !testing, |el| el.on_click(cx.listener(|this, _, _, dcx| this.test_proxy(dcx))))
                        .child(tr(if testing { "Testing..." } else { "Test" }).to_uppercase())))
                .when(!test_message.is_empty(), |el| el.child(create_form_hint(test_message, &ui)))
                .child(metroterm_ui::create_form_preview(&ui).min_h(px(96.0))
                    .child(create_form_hint(tr("SSH, Telnet and TCP sessions set to Global use this proxy. The proxy resolves destination host names. Changes affect new sessions only. Test opens a tunnel; it does not verify the remote endpoint."), &ui))))
                .when_some(validation_error, |el, error| el.child(create_form_hint(tr(&error).to_owned(), &ui))))
                .child(self.render_dialog_scrollbar(&ui, cx)))
            .child(create_dialog_footer(&ui)
                .child({
                    let button = create_dialog_secondary_button("global-proxy-cancel", &ui).relative();
                    #[cfg(test)]
                    let button = button.child(settings_button_probe(cancel_probe));
                    button.on_click(cx.listener(|this, _, window, dcx| this.close_self(window, dcx))).child(tr("Cancel").to_uppercase())
                })
                .child({
                    let button = create_dialog_primary_button("global-proxy-save", &ui).relative();
                    #[cfg(test)]
                    let button = button.child(settings_button_probe(save_probe));
                    button.on_click(cx.listener(|this, _, _, dcx| this.workbench.update(dcx, |wb, wcx| wb.save_global_proxy(wcx))))
                        .child(tr(if saving { "Saving..." } else { "Save" }).to_uppercase())
                        .child(create_icon(IconName::ArrowRight, 13.0, to_hsla(ui.control_bg)))
                }))
    }
}

impl Workbench {
    /// Select a proxy kind, defaulting the port for a newly chosen protocol.
    /// A jump route is kept in the draft (but only applied for the Jump Host
    /// kind) so switching away and back does not discard the chosen hops.
    pub(in crate::shell) fn set_draft_proxy_kind(&mut self, choice: ProxyKind) {
        if self.draft_proxy_kind != choice {
            self.draft_proxy_port = if choice == ProxyKind::HttpConnect {
                8080
            } else {
                1080
            };
        }
        self.draft_proxy_kind = choice;
        self.status_message.clear();
    }

    pub(in crate::shell) fn save_global_proxy(&mut self, cx: &mut Context<Self>) {
        self.commit_number_edit(cx);
        let host = self.draft_proxy_host.trim().to_owned();
        let port = self.draft_proxy_port;
        let spec = match self.draft_proxy_kind {
            ProxyKind::None => ProxySpec::None,
            ProxyKind::Global | ProxyKind::JumpHost => {
                self.status_message = "Invalid global proxy".into();
                cx.notify();
                return;
            }
            _ if host.is_empty() => {
                self.status_message = "Proxy host cannot be empty".into();
                cx.notify();
                return;
            }
            ProxyKind::Socks5 => ProxySpec::Socks5 { host, port },
            ProxyKind::HttpConnect => ProxySpec::HttpConnect { host, port },
        };
        let user = self.draft_proxy_username.trim();
        let user = (!user.is_empty() && spec != ProxySpec::None).then_some(user);
        if let Err(error) = metroterm_session::proxy::validate_settings(&spec, user) {
            self.status_message = format!("Invalid proxy settings: {error}");
            cx.notify();
            return;
        }
        if self.global_proxy_saving {
            return;
        }
        let username = user.map(str::to_owned);
        let secret = std::mem::take(&mut self.proxy_test_password);
        if spec != ProxySpec::None && username.is_none() && !secret.is_empty() {
            self.status_message =
                tr("Proxy username is required when a password is supplied.").to_owned();
            cx.notify();
            return;
        }
        if !self.draft_proxy_remember_password {
            // Do not persist or retain a password when the checkbox is off. Connections
            // prompt for it when authentication is required.
            self.finish_global_proxy_save(spec, username, None, cx);
            return;
        }
        if let Some(username) = username.as_ref() {
            if secret.is_empty() {
                if spec == self.global_proxy
                    && self.global_proxy_username.as_ref() == Some(username)
                    && self.global_proxy_credential_id.is_some()
                {
                    self.finish_global_proxy_save(
                        spec,
                        Some(username.clone()),
                        self.global_proxy_credential_id.clone(),
                        cx,
                    );
                } else {
                    self.status_message =
                        tr("Enter a password to save it in the system credential store.")
                            .to_owned();
                    cx.notify();
                }
                return;
            }
        } else {
            self.finish_global_proxy_save(spec, None, None, cx);
            return;
        }
        let username = username.expect("validated proxy username");
        self.global_proxy_save_seq = self.global_proxy_save_seq.wrapping_add(1);
        let seq = self.global_proxy_save_seq;
        self.global_proxy_saving = true;
        self.status_message = tr("Saving password to system credential store...").to_owned();
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let save_spec = spec.clone();
            let save_user = username.clone();
            let result = cx.background_executor().spawn(async move {
                metroterm_session::proxy::save_global_password(&save_spec, &save_user, secret)
            }).await;
            let _ = weak.update(cx, |wb, cx| {
                if wb.global_proxy_save_seq != seq || wb.layout.active_modal != Some(ActiveModal::ProxySettings) {
                    // A stale save has its own random slot and can never replace the active one.
                    // It may be left in the system store if cleanup is unavailable.
                    return;
                }
                wb.global_proxy_saving = false;
                match result {
                    Ok(id) if wb.draft_proxy_host.trim() == match &spec { ProxySpec::Socks5 { host, .. } | ProxySpec::HttpConnect { host, .. } => host, ProxySpec::None => "" }
                        && wb.draft_proxy_port == match &spec { ProxySpec::Socks5 { port, .. } | ProxySpec::HttpConnect { port, .. } => *port, ProxySpec::None => 0 }
                        && wb.draft_proxy_username.trim() == username
                        && wb.draft_proxy_remember_password
                        && matches!((&spec, wb.draft_proxy_kind), (ProxySpec::Socks5 { .. }, ProxyKind::Socks5) | (ProxySpec::HttpConnect { .. }, ProxyKind::HttpConnect)) => {
                        wb.finish_global_proxy_save(spec, Some(username), Some(id), cx);
                    }
                    Ok(_) => { wb.status_message = tr("Settings changed; save again.").to_owned(); cx.notify(); }
                    Err(_) => { wb.status_message = tr("Could not save the password in the system credential store; settings were not saved.").to_owned(); cx.notify(); }
                }
            });
        }).detach();
    }

    fn finish_global_proxy_save(
        &mut self,
        spec: ProxySpec,
        username: Option<String>,
        id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.global_proxy_username = username;
        self.global_proxy_credential_id = id;
        self.global_proxy = spec;
        self.close_modal_window(cx);
        self.status_message = tr("Global proxy saved; running sessions are unchanged.").to_owned();
        self.persist_workspaces();
        cx.notify();
    }
}

#[cfg(test)]
mod global_proxy_target_tests {
    use super::parse_global_proxy_test_target;
    #[test]
    fn test_target_parses_host_scheme_port_and_rejects_unsafe_inputs() {
        assert_eq!(
            parse_global_proxy_test_target("www.gstatic.com/generate_204"),
            Ok(("www.gstatic.com".into(), 443))
        );
        assert_eq!(
            parse_global_proxy_test_target("http://example.com:8080/path"),
            Ok(("example.com".into(), 8080))
        );
        assert_eq!(
            parse_global_proxy_test_target("https://[::1]:8443/"),
            Ok(("::1".into(), 8443))
        );
        for bad in [
            "",
            "ftp://example.com",
            "https://user:pass@example.com",
            "http://example.com:0",
        ] {
            assert!(parse_global_proxy_test_target(bad).is_err(), "{bad}");
        }
    }
}
