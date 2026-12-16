use super::*;

impl Workbench {
    fn clear_ssh_password_state(&mut self) {
        self.ssh_password.zeroize();
        self.ssh_remember_password = false;
        if self.active_input == ActiveTextInput::SshPassword {
            self.active_input = ActiveTextInput::None;
            self.edit_field = ActiveTextInput::None;
            self.ime_marked = None;
        }
    }

    fn finish_ssh_password_prompt(
        &mut self,
        clear_active_input: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ssh_password.zeroize();
        if clear_active_input || self.active_input == ActiveTextInput::SshPassword {
            self.active_input = ActiveTextInput::None;
        }
        self.edit_field = ActiveTextInput::None;
        self.ime_marked = None;
        if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            let fh = tab.primary_view.read(cx).focus_handle.clone();
            window.focus(&fh, cx);
        }
        cx.notify();
    }

    // Dropping either prompt closes its answer channel and cancels the pending
    // authentication/host approval. Do not retain a partially typed secret on lock.
    pub(in crate::shell) fn cancel_sensitive_ssh_prompts(&mut self) {
        self.ssh_prompt = None;
        self.ssh_password_prompt = None;
        self.clear_ssh_password_state();
    }

    pub(in crate::shell) fn discard_stale_ssh_prompts(&mut self) {
        if self
            .ssh_prompt
            .as_ref()
            .is_some_and(|(_, session, prompt)| !session.ssh_prompt_is_current(prompt))
        {
            self.ssh_prompt = None;
        }
        if self
            .ssh_password_prompt
            .as_ref()
            .is_some_and(|(_, session, prompt)| !session.ssh_password_prompt_is_current(prompt))
        {
            self.ssh_password_prompt = None;
            self.clear_ssh_password_state();
        }
    }

    pub(in crate::shell) fn respond_ssh_password(
        &mut self,
        submit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, session, prompt)) = self.ssh_password_prompt.take() {
            let secret = if submit && self.lock_view.is_none() {
                Some(Zeroizing::new(std::mem::take(&mut *self.ssh_password)))
            } else {
                None
            };
            if self.ssh_remember_password && matches!(prompt.kind, SessionAuthPromptKind::Password)
            {
                if let Some(secret) = secret {
                    let _ = session.answer_ssh_password_and_remember(prompt, secret);
                } else {
                    let _ = session.answer_ssh_password(prompt, None);
                }
            } else {
                let _ = session.answer_ssh_password(prompt, secret);
            }
        }
        self.finish_ssh_password_prompt(false, window, cx);
    }

    pub(in crate::shell) fn choose_ssh_stored_password(
        &mut self,
        forget: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, session, prompt)) = self.ssh_password_prompt.take() {
            if self.lock_view.is_none() {
                if forget {
                    let _ = session.forget_stored_ssh_password(prompt);
                } else {
                    let _ = session.use_stored_ssh_password(prompt);
                }
            }
        }
        self.ssh_remember_password = false;
        self.finish_ssh_password_prompt(true, window, cx);
    }

    pub(in crate::shell) fn choose_ssh_keyboard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, session, prompt)) = self.ssh_password_prompt.take() {
            if self.lock_view.is_none() {
                let _ = session.choose_ssh_keyboard_interactive(prompt);
            }
        }
        self.finish_ssh_password_prompt(true, window, cx);
    }

    /// Toggle the in-progress authentication prompt between password and
    /// private-key mode. Switching modes is answered by the worker, which asks
    /// for the method again, so the same window simply re-renders.
    pub(in crate::shell) fn switch_ssh_auth_method(
        &mut self,
        to_key: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((title, session, prompt)) = self.ssh_password_prompt.take() else {
            return;
        };
        let on_key_prompt = prompt.accepts_password_switch();
        if on_key_prompt == to_key {
            self.ssh_password_prompt = Some((title, session, prompt));
            return;
        }
        let answered = self.lock_view.is_none()
            && if to_key {
                session.choose_ssh_private_key(prompt)
            } else {
                session.use_ssh_password(prompt)
            };
        if !answered {
            // A stale prompt cannot be answered; drop it and let the poller
            // pick up the next question if the session is still alive.
            self.ssh_password.zeroize();
            self.edit_field = ActiveTextInput::None;
            self.ime_marked = None;
            self.active_input = ActiveTextInput::None;
            cx.notify();
            return;
        }
        self.ssh_password.zeroize();
        self.edit_field = ActiveTextInput::None;
        self.ime_marked = None;
        self.active_input = ActiveTextInput::SshPassword;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(in crate::shell) fn choose_ssh_private_key(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, session, prompt)) = self.ssh_password_prompt.take() {
            if self.lock_view.is_none() {
                let _ = session.choose_ssh_private_key(prompt);
            }
        }
        self.finish_ssh_password_prompt(true, window, cx);
    }

    /// Authentication prompt shown while connecting (password, private key,
    /// passphrase, keyboard-interactive or proxy password). The layout follows
    /// the reference design: AUTH badge + title, a session summary row, the
    /// question, a labelled masked input, an optional "Remember password"
    /// checkbox and CANCEL / CONTINUE actions.
    pub(in crate::shell) fn render_ssh_password_prompt(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let (tab, session, prompt) = self
            .ssh_password_prompt
            .as_ref()
            .expect("SSH password prompt exists");
        let is_password = matches!(prompt.kind, SessionAuthPromptKind::Password);
        let is_proxy = matches!(prompt.kind, SessionAuthPromptKind::ProxyPassword { .. });
        let is_keyboard = matches!(
            prompt.kind,
            SessionAuthPromptKind::KeyboardInteractive { .. }
        );
        let is_path = matches!(prompt.kind, SessionAuthPromptKind::PrivateKeyPath);
        let endpoint = prompt
            .endpoint
            .as_ref()
            .map(|endpoint| format!("{}@{}:{}", endpoint.username, endpoint.host, endpoint.port))
            .unwrap_or_else(|| {
                let host = if session.profile.host.contains(':') {
                    format!("[{}]", session.profile.host)
                } else {
                    session.profile.host.clone()
                };
                if session.profile.username.is_empty() {
                    format!("{host}:{}", session.profile.port)
                } else {
                    format!(
                        "{}@{host}:{}",
                        session.profile.username, session.profile.port
                    )
                }
            });
        let title = match prompt.kind {
            SessionAuthPromptKind::Password => "Password",
            SessionAuthPromptKind::ProxyPassword { .. } => "Proxy password",
            SessionAuthPromptKind::KeyboardInteractive { .. } => "Keyboard-interactive",
            SessionAuthPromptKind::PrivateKeyPath => "Private key",
            SessionAuthPromptKind::PrivateKeyPassphrase => "Key passphrase",
        };
        let prompt_text = match &prompt.kind {
            SessionAuthPromptKind::Password => format!("{endpoint}'s password:"),
            SessionAuthPromptKind::ProxyPassword {
                proxy_host,
                username,
            } => format!("{}: {}@{}", tr("Password"), username, proxy_host),
            SessionAuthPromptKind::KeyboardInteractive {
                question,
                index,
                total,
                ..
            } => format!("{question} ({index}/{total})"),
            SessionAuthPromptKind::PrivateKeyPath => {
                format!("{}: {endpoint}", tr("Private key path"))
            }
            SessionAuthPromptKind::PrivateKeyPassphrase => {
                format!("{}: {endpoint}", tr("Passphrase"))
            }
        };
        let input_label = match prompt.kind {
            SessionAuthPromptKind::Password | SessionAuthPromptKind::ProxyPassword { .. } => {
                "Password"
            }
            SessionAuthPromptKind::PrivateKeyPath => "Private key path",
            SessionAuthPromptKind::PrivateKeyPassphrase => "Passphrase",
            SessionAuthPromptKind::KeyboardInteractive { .. } => "Response",
        };
        let next_factor_keyboard = matches!(
            prompt.notice,
            Some(CredentialNotice::NextFactor { keyboard: true, .. })
        );
        let next_factor_key = matches!(
            prompt.notice,
            Some(CredentialNotice::NextFactor {
                public_key: true,
                ..
            })
        );
        // Password and private-key authentication share this window; the
        // method can be switched while the server still offers both.
        let on_key_prompt = prompt.accepts_password_switch();
        let offers_method_switch = is_password
            || (on_key_prompt
                && !matches!(
                    prompt.notice,
                    Some(CredentialNotice::NextFactor {
                        public_key: false,
                        ..
                    })
                ));
        let show_credential_actions = is_password && prompt.notice.is_some();
        let show_method_actions =
            is_password && (next_factor_keyboard || next_factor_key || prompt.attempt > 1);
        div()
            .id("ssh-password-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(gpui::black().opacity(0.45))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w(px(480.0))
                    .max_w_full()
                    .bg(to_hsla(ui.menu_bg))
                    .border_1()
                    .border_color(to_hsla(ui.window_border))
                    .shadow(Self::floating_menu_shadows(ui))
                    .flex()
                    .flex_col()
                    .child(create_dialog_embedded_titlebar(
                        ui,
                        tr("Auth"),
                        tr(title),
                        div(),
                    ))
                    .child(
                        create_dialog_padded_content()
                            // Session summary: icon + session name + endpoint.
                            .child(metroterm_ui::create_info_row(ui, IconName::Server, tab, &endpoint))
                            // Question for this authentication step.
                            .child(
                                div()
                                    .text_size(metroterm_ui::ui_text_size(12.0))
                                    .text_color(to_hsla(ui.ink))
                                    .child(prompt_text),
                            )
                            .when(is_proxy, |el| {
                                el.child(create_form_hint(
                                    tr("Proxy credentials are sent in plaintext to the proxy. Use a trusted network."),
                                    ui,
                                ))
                            })
                            .when(is_keyboard, |el| {
                                let SessionAuthPromptKind::KeyboardInteractive {
                                    name,
                                    instructions,
                                    ..
                                } = &prompt.kind
                                else {
                                    unreachable!()
                                };
                                el.when(!name.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_size(metroterm_ui::ui_text_size(12.0))
                                            .text_color(to_hsla(ui.ink))
                                            .child(name.clone()),
                                    )
                                })
                                .when(!instructions.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_size(metroterm_ui::ui_text_size(12.0))
                                            .text_color(to_hsla(ui.ink))
                                            .child(instructions.clone()),
                                    )
                                })
                            })
                            .when_some(prompt.notice, |el, notice| {
                                let message = match notice {
                                    CredentialNotice::NotFound => tr("No saved password for this verified host and account.").to_string(),
                                    CredentialNotice::Unavailable => tr("System credential service is unavailable or locked.").to_string(),
                                    CredentialNotice::Deleted => tr("Saved password deleted, if present.").to_string(),
                                    CredentialNotice::Rejected => tr("The saved password was rejected.").to_string(),
                                    CredentialNotice::NextFactor { password, keyboard, public_key } => {
                                        let mut methods = Vec::new();
                                        if password { methods.push(tr("Password")); }
                                        if keyboard { methods.push(tr("Keyboard-interactive")); }
                                        if public_key { methods.push(tr("Private key")); }
                                        format!("{} {}", tr("Additional authentication required; allowed methods:"), methods.join(", "))
                                    }
                                };
                                el.child(
                                    div()
                                        .text_size(metroterm_ui::ui_text_size(12.0))
                                        .text_color(to_hsla(ui.ink))
                                        .child(message),
                                )
                            })
                            .when(prompt.attempt > 1, |el| {
                                el.child(
                                    div()
                                        .text_size(metroterm_ui::ui_text_size(12.0))
                                        .text_color(to_hsla(ui.ink))
                                        .child(tr("Authentication failed; try again.")),
                                )
                            })
                            .when(!is_password, |el| {
                                el.child(
                                    div()
                                        .text_size(metroterm_ui::ui_text_size(12.0))
                                        .text_color(to_hsla(ui.ink))
                                        .child(tr(if is_path {
                                            "The key path is not saved."
                                        } else {
                                            "The response is not saved and is always masked."
                                        })),
                                )
                            })
                            .when(offers_method_switch, |el| {
                                el.child(
                                    create_segmented_group(ui).children([
                                        create_segmented_option(
                                            "ssh-auth-method-password",
                                            !on_key_prompt,
                                            true,
                                            ui,
                                        )
                                        .on_click(cx.listener(|this, _, window, dcx| {
                                            this.switch_ssh_auth_method(false, window, dcx)
                                        }))
                                        .child(tr("Password").to_uppercase()),
                                        create_segmented_option(
                                            "ssh-auth-method-key",
                                            on_key_prompt,
                                            true,
                                            ui,
                                        )
                                        .on_click(cx.listener(|this, _, window, dcx| {
                                            this.switch_ssh_auth_method(true, window, dcx)
                                        }))
                                        .child(tr("Private key").to_uppercase()),
                                    ]),
                                )
                            })
                            .child(create_form_label(tr(input_label).to_uppercase(), ui))
                            .child(self.lock_password_field(
                                "ssh-password-input",
                                ActiveTextInput::SshPassword,
                                tr(match prompt.kind {
                                    SessionAuthPromptKind::Password
                                    | SessionAuthPromptKind::ProxyPassword { .. } => "Password",
                                    SessionAuthPromptKind::PrivateKeyPath => "Private key path",
                                    SessionAuthPromptKind::PrivateKeyPassphrase => {
                                        "Passphrase (empty for an unencrypted key)"
                                    }
                                    _ => "Response",
                                }),
                                cx,
                            ))
                            .when(is_password, |el| {
                                el.child(
                                    create_checkbox(
                                        "ssh-remember-password",
                                        self.ssh_remember_password,
                                        tr("Remember password"),
                                        ui,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.ssh_remember_password =
                                            !this.ssh_remember_password;
                                        cx.notify();
                                    })),
                                )
                            })
                            .when(show_credential_actions, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .gap(px(8.0))
                                        .child(
                                            create_dialog_secondary_button("ssh-use-saved", ui)
                                                .child(tr("Use saved password"))
                                                .on_click(cx.listener(
                                                    |this, _, window, cx| {
                                                        this.choose_ssh_stored_password(
                                                            false, window, cx,
                                                        )
                                                    },
                                                )),
                                        )
                                        .child(
                                            create_dialog_secondary_button("ssh-forget-saved", ui)
                                                .child(tr("Forget saved password"))
                                                .on_click(cx.listener(
                                                    |this, _, window, cx| {
                                                        this.choose_ssh_stored_password(
                                                            true, window, cx,
                                                        )
                                                    },
                                                )),
                                        ),
                                )
                            })
                            .when(show_method_actions, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .gap(px(8.0))
                                        .when(next_factor_keyboard, |el| {
                                            el.child(
                                                create_dialog_secondary_button(
                                                    "ssh-keyboard-auth",
                                                    ui,
                                                )
                                                .child(tr("Use keyboard-interactive"))
                                                .on_click(cx.listener(
                                                    |this, _, window, cx| {
                                                        this.choose_ssh_keyboard(window, cx)
                                                    },
                                                )),
                                            )
                                        })
                                        .when(next_factor_key, |el| {
                                            el.child(
                                                create_dialog_secondary_button(
                                                    "ssh-private-key-auth",
                                                    ui,
                                                )
                                                .child(tr("Use private key"))
                                                .on_click(cx.listener(
                                                    |this, _, window, cx| {
                                                        this.choose_ssh_private_key(window, cx)
                                                    },
                                                )),
                                            )
                                        }),
                                )
                            }),
                    )
                    .child(
                        create_dialog_footer(ui)
                            .child(
                                create_dialog_secondary_button("ssh-password-cancel", ui)
                                    .child(tr("Cancel").to_uppercase())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.respond_ssh_password(false, window, cx)
                                    })),
                            )
                            .child(
                                create_dialog_primary_button("ssh-password-submit", ui)
                                    .child(tr("Continue").to_uppercase())
                                    .child(create_icon(
                                        IconName::ArrowRight,
                                        14.0,
                                        to_hsla(ui.primary_button_ink),
                                    ))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.respond_ssh_password(true, window, cx)
                                    })),
                            ),
                    ),
            )
    }

    pub(in crate::shell) fn respond_ssh_prompt(
        &mut self,
        approve: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, session, prompt)) = self.ssh_prompt.take() {
            let _ = session.answer_ssh_prompt(prompt, approve && self.lock_view.is_none());
        }
        if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            let fh = tab.primary_view.read(cx).focus_handle.clone();
            window.focus(&fh, cx);
        }
        cx.notify();
    }

    /// Trust this host key for the current connection only; the next
    /// connection asks again because nothing is written to `known_hosts`.
    pub(in crate::shell) fn respond_ssh_prompt_once(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, session, prompt)) = self.ssh_prompt.take() {
            if self.lock_view.is_none() {
                let _ = session.answer_ssh_prompt_once(prompt);
            } else {
                let _ = session.answer_ssh_prompt(prompt, false);
            }
        }
        if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            let fh = tab.primary_view.read(cx).focus_handle.clone();
            window.focus(&fh, cx);
        }
        cx.notify();
    }

    /// Unknown-host-key confirmation. Follows the reference design: SECURITY
    /// badge + title, session summary row, the host/fingerprint explanation and
    /// CANCEL / ACCEPT ONCE / ACCEPT & SAVE actions.
    pub(in crate::shell) fn render_ssh_prompt(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = &self.theme.ui;
        let (tab, session, prompt) = self.ssh_prompt.as_ref().expect("SSH prompt exists");
        let identity = &prompt.identity;
        let host_port = if identity.host.contains(':') {
            format!("[{}]:{}", identity.host, identity.port)
        } else {
            format!("{}:{}", identity.host, identity.port)
        };
        let host = if identity.host.contains(':') {
            format!("[{}]", identity.host)
        } else {
            identity.host.clone()
        };
        let endpoint = if session.profile.username.is_empty() {
            format!("{host}:{}", identity.port)
        } else {
            format!("{}@{host}:{}", session.profile.username, identity.port)
        };
        div()
            .id("ssh-host-key-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(gpui::black().opacity(0.45))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w(px(480.0))
                    .max_w_full()
                    .bg(to_hsla(ui.menu_bg))
                    .border_1()
                    .border_color(to_hsla(ui.window_border))
                    .shadow(Self::floating_menu_shadows(ui))
                    .flex()
                    .flex_col()
                    .child(create_dialog_embedded_titlebar(
                        ui,
                        tr("Security"),
                        tr("Unknown host key"),
                        div(),
                    ))
                    .child(
                        create_dialog_padded_content()
                            .child(metroterm_ui::create_info_row(ui, IconName::Lock, tab, &endpoint))
                            .child(
                                div()
                                    .text_size(metroterm_ui::ui_text_size(12.0))
                                    .text_color(to_hsla(ui.ink))
                                    .child(
                                        tr("The authenticity of host '{host}' can't be established.")
                                            .replace("{host}", &host_port),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(metroterm_ui::ui_text_size(12.0))
                                    .text_color(to_hsla(ui.ink))
                                    .child(format!(
                                        "{} {}",
                                        identity.algorithm,
                                        tr("key fingerprint is")
                                    )),
                            )
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(3.0))
                                    .bg(to_hsla(ui.active))
                                    .font_family(self.mono_font_family.clone())
                                    .text_size(metroterm_ui::ui_text_size(12.0))
                                    .text_color(to_hsla(ui.ink))
                                    .child(identity.fingerprint.clone()),
                            )
                            .child(
                                div()
                                    .text_size(metroterm_ui::ui_text_size(12.0))
                                    .text_color(to_hsla(ui.ink))
                                    .child(tr("Are you sure you want to continue connecting?")),
                            ),
                    )
                    .child(
                        create_dialog_footer(ui)
                            .child(
                                create_dialog_secondary_button("ssh-host-key-cancel", ui)
                                    .child(tr("Cancel").to_uppercase())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.respond_ssh_prompt(false, window, cx)
                                    })),
                            )
                            .child(
                                create_dialog_secondary_button("ssh-host-key-accept-once", ui)
                                    .child(tr("Accept once").to_uppercase())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.respond_ssh_prompt_once(window, cx)
                                    })),
                            )
                            .child(
                                create_dialog_primary_button("ssh-host-key-accept", ui)
                                    .child(tr("Accept & save").to_uppercase())
                                    .child(create_icon(
                                        IconName::ArrowRight,
                                        14.0,
                                        to_hsla(ui.primary_button_ink),
                                    ))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.respond_ssh_prompt(true, window, cx)
                                    })),
                            ),
                    ),
            )
    }
}
