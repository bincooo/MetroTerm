//! 对话框窗口的键盘事件处理。

use super::*;

impl MetroDialogWindow {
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
                            _ if wb.lock_state.lock_settings.has_password() => {
                                ActiveTextInput::LockCurrent
                            }
                            _ => ActiveTextInput::LockPassword,
                        };
                        wb.edit_field = ActiveTextInput::None;
                        wb.reset_caret();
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
                        wb.reset_caret();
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
                            wb.draft_state.jump_auth = choice;
                            if choice != SshAuthPreference::Password {
                                wb.draft_state.jump_password.zeroize();
                                wb.draft_state.jump_remember_password = false;
                            }
                            if !matches!(
                                choice,
                                SshAuthPreference::Auto | SshAuthPreference::PrivateKey
                            ) {
                                wb.draft_state.jump_identity_file.clear();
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
                    let result = self.workbench.update(cx, |wb, wcx| {
                        let result = wb.add_jump_host_from_form();
                        wb.status_message = result.as_ref().err().cloned().unwrap_or_default();
                        wcx.notify();
                        result
                    });
                    if result.is_ok() {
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
                            wb.tunnels_panel.update(wcx, |panel, pcx| {
                                panel.draft_mut().session_tab = Some(id);
                                pcx.notify();
                            });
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
            let profiles = self.workbench.read(cx).ssh_explorer_profiles(cx);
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
                            let result = wb.toggle_jump_host_from_profile(&profile);
                            wb.status_message = result.err().unwrap_or_default();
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
                (
                    wb.palette_query.to_lowercase(),
                    Self::palette_commands(wb, &*cx),
                )
            };
            if let Some(command) = commands.into_iter().find(|command| {
                !command.disabled
                    && (query.is_empty() || command.keywords.to_lowercase().contains(&query))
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
                let dynamic = wb.tunnel_draft_is_dynamic(wcx);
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
                wb.reset_caret();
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
                            if wb.draft_state.draft_transport == TransportKind::Ssh =>
                        {
                            ActiveTextInput::NewSessionUser
                        }
                        ActiveTextInput::NewSessionHost
                            if matches!(
                                wb.draft_state.draft_transport,
                                TransportKind::Telnet | TransportKind::RawTcp
                            ) =>
                        {
                            ActiveTextInput::NumberField("ns-port")
                        }
                        ActiveTextInput::NewSessionHost
                            if wb.draft_state.draft_transport == TransportKind::Serial =>
                        {
                            ActiveTextInput::NumberField("ns-baud")
                        }
                        ActiveTextInput::NewSessionUser => ActiveTextInput::NumberField("ns-port"),
                        _ => ActiveTextInput::NewSessionName,
                    };
                    if let ActiveTextInput::NumberField(field) = wb.active_input {
                        wb.start_number_edit(field, wcx);
                    }
                    wb.reset_caret();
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
}
