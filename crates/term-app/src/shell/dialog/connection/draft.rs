//! 会话草稿的提交、跳板链路编辑与默认模板保存逻辑。

use super::*;

impl Workbench {
    /// Select an SSH authentication method, clearing inputs that no longer apply.
    pub(in crate::shell) fn set_draft_ssh_auth(&mut self, choice: SshAuthPreference) {
        if self.draft_state.draft_ssh_auth == choice {
            return;
        }
        self.draft_state.draft_ssh_auth = choice;
        if choice != SshAuthPreference::Password {
            self.draft_state.draft_ssh_password.zeroize();
            self.draft_state.draft_ssh_remember_password = false;
        }
        if !matches!(
            choice,
            SshAuthPreference::Auto | SshAuthPreference::PrivateKey
        ) {
            self.draft_state.draft_identity_file.clear();
        }
        if self.active_input == ActiveTextInput::NewSessionPassword {
            self.active_input = ActiveTextInput::None;
            self.edit_field = ActiveTextInput::None;
        }
    }

    /// Reject a hop that duplicates an existing hop or the target endpoint.
    fn jump_endpoint_conflict(
        &self,
        host: &str,
        port: u16,
        extra: Option<&term_core::SshJump>,
    ) -> bool {
        let mut seen = std::collections::HashSet::new();
        let (th, tp) = (
            self.draft_state.draft_session_host.trim(),
            self.draft_state.draft_session_port,
        );
        if !th.is_empty() && tp != 0 {
            seen.insert((th.to_ascii_lowercase(), tp));
        }
        let check = |hop: &term_core::SshJump,
                     seen: &mut std::collections::HashSet<(String, u16)>| {
            seen.insert((hop.host.trim().to_ascii_lowercase(), hop.port))
        };
        for hop in &self.draft_state.draft_ssh_jumps {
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
    pub(in crate::shell) fn append_jump_hop(
        &mut self,
        hop: term_core::SshJump,
    ) -> Result<(), String> {
        if self.draft_state.draft_ssh_jumps.len() >= 8 {
            return Err("Invalid SSH jump route: SSH jump route exceeds eight hops".into());
        }
        if hop.host.trim().is_empty() || hop.port == 0 || hop.username.trim().is_empty() {
            return Err("Invalid SSH jump route: SSH jump must be user@host:port".into());
        }
        if self.jump_endpoint_conflict(&hop.host, hop.port, Some(&hop)) {
            return Err(
                "Invalid SSH jump route: SSH jump route contains a repeated endpoint".into(),
            );
        }
        self.draft_state.draft_ssh_jumps.push(hop);
        Ok(())
    }

    /// SSH profiles configured in the Explorer that can be used as jump hosts.
    /// The session being edited/created is excluded so it cannot hop through
    /// itself.
    #[must_use]
    pub(in crate::shell) fn ssh_explorer_profiles(&self, cx: &App) -> Vec<ConnectionProfile> {
        let self_id = self.draft_state.editing_profile_id.as_deref().or_else(|| {
            self.draft_state
                .saving_as_profile
                .as_ref()
                .map(|p| p.id.as_str())
        });
        self.explorer_tree(cx)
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
    ) -> Result<(), String> {
        if profile.transport != TransportKind::Ssh {
            return Err("Invalid SSH jump route: only SSH profiles can be jump hosts".into());
        }
        let hop = term_core::SshJump {
            host: profile.host.trim().to_owned(),
            port: if profile.port == 0 { 22 } else { profile.port },
            username: if profile.username.trim().is_empty() {
                self.draft_state.draft_session_user.trim().to_owned()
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
            self.draft_state.draft_session_user.trim()
        } else {
            profile.username.trim()
        };
        self.draft_state.draft_ssh_jumps.iter().any(|hop| {
            hop.from_profile
                && hop.port == port
                && hop.host.eq_ignore_ascii_case(host)
                && hop.username == username
        })
    }

    /// Toggle an Explorer profile hop: remove it when already present, otherwise
    /// append it. Returns an error so the menu can surface duplicate/limit
    /// failures without closing.
    pub(in crate::shell) fn toggle_jump_host_from_profile(
        &mut self,
        profile: &ConnectionProfile,
    ) -> Result<(), String> {
        let host = profile.host.trim();
        let port = if profile.port == 0 { 22 } else { profile.port };
        let username = if profile.username.trim().is_empty() {
            self.draft_state.draft_session_user.trim().to_owned()
        } else {
            profile.username.trim().to_owned()
        };
        if let Some(index) = self.draft_state.draft_ssh_jumps.iter().position(|hop| {
            hop.from_profile
                && hop.port == port
                && hop.host.eq_ignore_ascii_case(host)
                && hop.username == username
        }) {
            self.remove_jump_host(index);
            self.status_message.clear();
            return Ok(());
        }
        self.add_jump_host_from_profile(profile)
    }

    /// Validate and append the custom jump-host form. Returns an error or empty.
    /// When a hop is being edited (`editing_jump_index`), the form replaces that
    /// hop in place instead of appending a new one.
    pub(in crate::shell) fn add_jump_host_from_form(&mut self) -> Result<(), String> {
        let user = self.draft_state.jump_user.trim().to_owned();
        let host = self.draft_state.jump_host.trim().to_owned();
        let port = self.draft_state.jump_port.trim().to_owned();
        if user.is_empty() || host.is_empty() || port.is_empty() {
            return Err("Invalid SSH jump route: SSH jump must be user@host:port".into());
        }
        let Ok(port) = port.parse::<u16>() else {
            return Err("Invalid SSH jump route: SSH jump port is invalid".into());
        };
        let hop = term_core::SshJump {
            host,
            port,
            username: user,
            auth: self.draft_state.jump_auth,
            identity_file: (matches!(
                self.draft_state.jump_auth,
                SshAuthPreference::Auto | SshAuthPreference::PrivateKey
            ) && !self.draft_state.jump_identity_file.trim().is_empty())
            .then(|| self.draft_state.jump_identity_file.trim().to_owned()),
            remember_password: self.draft_state.jump_remember_password
                && self.draft_state.jump_auth == SshAuthPreference::Password,
            from_profile: false,
        };
        let error = if let Some(index) = self.draft_state.editing_jump_index.take() {
            self.replace_jump_hop(index, hop)
        } else {
            self.append_jump_hop(hop)
        };
        if error.is_ok() {
            self.clear_jump_form();
        }
        error
    }

    /// Replace the hop at `index` with an edited hop. Rejects duplicates against
    /// the other hops and the target endpoint; keeps the typed password bound to
    /// the new endpoint when one was entered.
    fn replace_jump_hop(&mut self, index: usize, hop: term_core::SshJump) -> Result<(), String> {
        if index >= self.draft_state.draft_ssh_jumps.len() {
            return Err("Invalid SSH jump route: SSH jump route changed".into());
        }
        if hop.host.trim().is_empty() || hop.port == 0 || hop.username.trim().is_empty() {
            return Err("Invalid SSH jump route: SSH jump must be user@host:port".into());
        }
        let old = self.draft_state.draft_ssh_jumps[index].clone();
        if self.jump_endpoint_conflict(&hop.host, hop.port, Some(&hop)) {
            return Err(
                "Invalid SSH jump route: SSH jump route contains a repeated endpoint".into(),
            );
        }
        // Drop any password typed for the old endpoint unless the endpoint is unchanged.
        let endpoint_changed = old.port != hop.port
            || !old.host.eq_ignore_ascii_case(&hop.host)
            || old.username != hop.username;
        if endpoint_changed || hop.auth != SshAuthPreference::Password {
            self.draft_state.draft_jump_passwords.retain(|entry| {
                !(entry.port == old.port
                    && entry.host.eq_ignore_ascii_case(&old.host)
                    && entry.username == old.username)
            });
        }
        if hop.auth == SshAuthPreference::Password && !self.draft_state.jump_password.is_empty() {
            self.draft_state.draft_jump_passwords.retain(|entry| {
                !(entry.port == hop.port
                    && entry.host.eq_ignore_ascii_case(&hop.host)
                    && entry.username == hop.username)
            });
            self.draft_state
                .draft_jump_passwords
                .push(term_core::SshJumpPassword {
                    host: hop.host.clone(),
                    port: hop.port,
                    username: hop.username.clone(),
                    password: Zeroizing::new(self.draft_state.jump_password.to_string()),
                });
        }
        self.draft_state.draft_ssh_jumps[index] = hop;
        Ok(())
    }

    /// Reset the custom hop form and leave edit mode.
    pub(in crate::shell) fn clear_jump_form(&mut self) {
        self.draft_state.editing_jump_index = None;
        self.draft_state.jump_user.clear();
        self.draft_state.jump_host.clear();
        self.draft_state.jump_port = "22".into();
        self.draft_state.jump_auth = SshAuthPreference::Auto;
        self.draft_state.jump_identity_file.clear();
        self.draft_state.jump_password.zeroize();
        self.draft_state.jump_remember_password = false;
    }

    /// Load an existing custom hop into the form so the dialog edits it in place.
    /// Hops added from an Explorer SSH profile mirror that profile and are not
    /// editable here, so they are ignored.
    pub(in crate::shell) fn load_jump_form(&mut self, index: usize) {
        let Some(hop) = self.draft_state.draft_ssh_jumps.get(index).cloned() else {
            return;
        };
        if hop.from_profile {
            return;
        }
        self.draft_state.editing_jump_index = Some(index);
        self.draft_state.jump_user = hop.username;
        self.draft_state.jump_host = hop.host;
        self.draft_state.jump_port = hop.port.to_string();
        self.draft_state.jump_auth = hop.auth;
        self.draft_state.jump_identity_file = hop.identity_file.unwrap_or_default();
        self.draft_state.jump_remember_password = hop.remember_password;
        self.draft_state.jump_password.zeroize();
    }

    /// Move a jump host from one position to another, keeping connection order.
    pub(in crate::shell) fn move_jump_host(&mut self, from: usize, to: usize) {
        if from >= self.draft_state.draft_ssh_jumps.len()
            || to >= self.draft_state.draft_ssh_jumps.len()
            || from == to
        {
            return;
        }
        let hop = self.draft_state.draft_ssh_jumps.remove(from);
        self.draft_state.draft_ssh_jumps.insert(to, hop);
    }

    /// Remove one jump host by index and drop any typed password bound to it.
    pub(in crate::shell) fn remove_jump_host(&mut self, index: usize) {
        if index < self.draft_state.draft_ssh_jumps.len() {
            let hop = self.draft_state.draft_ssh_jumps.remove(index);
            self.draft_state.draft_jump_passwords.retain(|entry| {
                !(entry.port == hop.port
                    && entry.host.eq_ignore_ascii_case(&hop.host)
                    && entry.username == hop.username)
            });
        }
    }

    pub(in crate::shell) fn reset_session_draft(&mut self) {
        self.proxy_state.global_proxy_save_seq =
            self.proxy_state.global_proxy_save_seq.wrapping_add(1);
        self.proxy_state.global_proxy_saving = false;
        self.draft_state.draft_session_name = i18n("New session").to_owned();
        self.draft_state.draft_session_host.clear();
        self.draft_state.draft_session_term.clear();
        self.draft_state.draft_session_user = std::env::var("USER").unwrap_or_default();
        self.draft_state.draft_ssh_jumps.clear();
        self.draft_state.draft_jump_passwords.clear();
        self.draft_state.draft_identity_file.clear();
        self.draft_state.draft_ssh_password.zeroize();
        self.draft_state.draft_ssh_remember_password = false;
        self.draft_state.jump_user = std::env::var("USER").unwrap_or_default();
        self.draft_state.jump_host.clear();
        self.draft_state.jump_port = "22".into();
        self.draft_state.jump_password.zeroize();
        self.draft_state.draft_default_shell = self.default_shell.clone();
        self.draft_state.draft_default_ssh_port = self.default_ssh_port;
        self.draft_state.draft_session_port = self.default_ssh_port;
        self.draft_state.draft_local_echo = false;
        self.draft_state.draft_sftp_enabled = true;
        self.draft_state.draft_serial = SerialSettings::default();
        self.proxy_state.draft_proxy_kind = ProxyKind::None;
        self.proxy_state.draft_proxy_host.clear();
        self.proxy_state.draft_proxy_username.clear();
        self.proxy_state.proxy_test_password.zeroize();
        self.draft_session_proxy_remember = false;
        self.proxy_state.draft_session_proxy_credential_id = None;
        self.proxy_state.session_proxy_save_seq =
            self.proxy_state.session_proxy_save_seq.wrapping_add(1);
        self.proxy_state.draft_proxy_port = 1080;
        self.draft_state.draft_ssh_auth = SshAuthPreference::Auto;
        self.draft_state.draft_transport = TransportKind::Ssh;
        if let Some(default) = self.default_session.clone() {
            self.populate_session_draft(&default);
            self.draft_state.draft_parent_folder = None;
        }
    }

    pub(in crate::shell) fn open_save_session_as(&mut self, cx: &mut Context<Self>) {
        if self.lock_state.lock_view.is_some() {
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
        self.draft_state.editing_profile_id = None;
        self.draft_state.editing_defaults = false;
        self.populate_session_draft(&profile);
        self.draft_state.draft_session_name = format!("{} {}", profile.name, i18n("Copy"));
        self.draft_state.saving_as_profile = Some(profile);
        self.status_message.clear();
        self.open_modal_window(ActiveModal::NewSession, cx);
    }

    pub(in crate::shell) fn open_default_session_settings(&mut self, cx: &mut Context<Self>) {
        self.reset_session_draft();
        self.draft_state.editing_profile_id = None;
        self.draft_state.editing_defaults = true;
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
        let name = self.draft_state.draft_session_name.trim().to_owned();
        let proxy = if matches!(
            self.draft_state.draft_transport,
            TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp
        ) {
            match self.proxy_state.draft_proxy_kind {
                ProxyKind::None | ProxyKind::Global | ProxyKind::JumpHost => ProxySpec::None,
                ProxyKind::Socks5 => ProxySpec::Socks5 {
                    host: self.proxy_state.draft_proxy_host.trim().to_owned(),
                    port: self.proxy_state.draft_proxy_port,
                },
                ProxyKind::HttpConnect => ProxySpec::HttpConnect {
                    host: self.proxy_state.draft_proxy_host.trim().to_owned(),
                    port: self.proxy_state.draft_proxy_port,
                },
            }
        } else {
            ProxySpec::None
        };
        // 领域校验已下沉到 `term_core::draft`，可脱离 GPUI 单测。
        let draft = term_core::draft::SessionDraft {
            name: name.clone(),
            transport: self.draft_state.draft_transport,
            host: self.draft_state.draft_session_host.clone(),
            user: self.draft_state.draft_session_user.clone(),
            port: self.draft_state.draft_session_port,
            term: self.draft_state.draft_session_term.clone(),
            identity_file: self.draft_state.draft_identity_file.clone(),
            serial: self.draft_state.draft_serial.clone(),
            proxy: proxy.clone(),
            custom_proxy: matches!(
                self.proxy_state.draft_proxy_kind,
                ProxyKind::Socks5 | ProxyKind::HttpConnect
            ),
            proxy_username: self.proxy_state.draft_proxy_username.clone(),
            ssh_jumps: self.draft_state.draft_ssh_jumps.clone(),
            use_jump_host: self.proxy_state.draft_proxy_kind == ProxyKind::JumpHost,
            editing_defaults: self.draft_state.editing_defaults,
            default_ssh_port: self.draft_state.draft_default_ssh_port,
            default_shell: self.draft_state.draft_default_shell.clone(),
        };
        if let Err(error) = term_core::draft::validate(&draft) {
            self.status_message = error.to_string();
            cx.notify();
            return;
        }
        let ssh_jumps = if self.draft_state.draft_transport == TransportKind::Ssh
            && self.proxy_state.draft_proxy_kind == ProxyKind::JumpHost
        {
            self.draft_state.draft_ssh_jumps.clone()
        } else {
            Vec::new()
        };
        let editing = self.draft_state.editing_profile_id.clone();
        let previous = editing
            .as_ref()
            .and_then(|id| self.explorer_profile(cx, id));
        if editing.is_some() && previous.is_none() {
            self.status_message = "Session configuration does not exist".into();
            cx.notify();
            return;
        }
        let local = self.draft_state.draft_transport == TransportKind::Local;
        let mut profile = ConnectionProfile {
            id: previous.as_ref().map_or_else(
                || self.explorer_fresh_id(cx, "conn-custom"),
                |p| p.id.clone(),
            ),
            name,
            folder_id: self
                .draft_state
                .draft_parent_folder
                .clone()
                .filter(|id| self.explorer_folder_exists(cx, id)),
            transport: self.draft_state.draft_transport,
            host: if local {
                "localhost".into()
            } else {
                self.draft_state.draft_session_host.trim().to_owned()
            },
            port: match self.draft_state.draft_transport {
                TransportKind::Local => 0,
                TransportKind::Serial => previous
                    .as_ref()
                    .filter(|p| p.transport == TransportKind::Serial)
                    .map_or(0, |p| p.port),
                _ => self.draft_state.draft_session_port,
            },
            username: self.draft_state.draft_session_user.trim().to_owned(),
            shell: if local && !self.draft_state.draft_session_host.trim().is_empty() {
                Some(self.draft_state.draft_session_host.trim().to_owned())
            } else {
                None
            },
            term: {
                let term = self.draft_state.draft_session_term.trim();
                (!term.is_empty()).then(|| term.to_owned())
            },
            initial_cwd: previous
                .as_ref()
                .or(self.draft_state.saving_as_profile.as_ref())
                .filter(|p| p.transport == self.draft_state.draft_transport)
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
                self.proxy_state.draft_proxy_kind,
                ProxyKind::Socks5 | ProxyKind::HttpConnect
            ) && !self.proxy_state.draft_proxy_username.trim().is_empty()
            {
                Some(self.proxy_state.draft_proxy_username.trim().to_owned())
            } else {
                None
            },
            use_global_proxy: self.proxy_state.draft_proxy_kind == ProxyKind::Global
                && matches!(
                    self.draft_state.draft_transport,
                    TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp
                ),
            proxy_remember_password: matches!(
                self.proxy_state.draft_proxy_kind,
                ProxyKind::Socks5 | ProxyKind::HttpConnect
            ) && self.draft_session_proxy_remember,
            proxy_credential_id: matches!(
                self.proxy_state.draft_proxy_kind,
                ProxyKind::Socks5 | ProxyKind::HttpConnect
            )
            .then(|| self.proxy_state.draft_session_proxy_credential_id.clone())
            .flatten(),
            global_proxy_credential_id: None,
            favorite: previous.as_ref().is_some_and(|p| p.favorite),
            local_echo: self.draft_state.draft_local_echo,
            sftp_enabled: self.draft_state.draft_sftp_enabled,
            ssh_auth: self.draft_state.draft_ssh_auth,
            ssh_identity_file: if (!matches!(
                self.draft_state.draft_transport,
                TransportKind::Local
            ) || self.draft_state.editing_defaults)
                && !self.draft_state.draft_identity_file.trim().is_empty()
            {
                Some(self.draft_state.draft_identity_file.trim().to_owned())
            } else {
                None
            },
            ssh_jumps,
            ssh_remember_password: self.draft_state.draft_ssh_remember_password
                && self.draft_state.draft_ssh_auth == SshAuthPreference::Password
                && self.draft_state.draft_transport == TransportKind::Ssh,
            serial: self.draft_state.draft_serial.clone(),
        };
        // The draft password is consumed only for a new, immediately connecting
        // SSH session; a Save-As copy or an edit never carries it forward.
        let initial_password = if self.draft_state.draft_transport == TransportKind::Ssh
            && self.draft_state.draft_ssh_auth == SshAuthPreference::Password
            && self.draft_state.saving_as_profile.is_none()
            && !self.draft_state.draft_ssh_password.is_empty()
        {
            Some(Zeroizing::new(
                self.draft_state.draft_ssh_password.to_string(),
            ))
        } else {
            None
        };
        // Ephemeral hop passwords follow the same rule: used only for a new
        // session that connects immediately, then dropped.
        let jump_passwords = if self.draft_state.draft_transport == TransportKind::Ssh
            && self.draft_state.saving_as_profile.is_none()
        {
            std::mem::take(&mut self.draft_state.draft_jump_passwords)
        } else {
            self.draft_state.draft_jump_passwords.clear();
            Vec::new()
        };
        self.draft_state.draft_ssh_password.zeroize();

        // Opt-in per-session proxy password storage. When the checkbox is on and a
        // password was typed, persist it in the OS credential store first; only then
        // save/spawn, so the profile never references a slot that was not written.
        let proxy_password = std::mem::take(&mut *self.proxy_state.proxy_test_password);
        if profile.proxy_remember_password
            && !proxy_password.is_empty()
            && matches!(
                self.proxy_state.draft_proxy_kind,
                ProxyKind::Socks5 | ProxyKind::HttpConnect
            )
        {
            let Some(username) = profile.proxy_username.clone() else {
                self.status_message =
                    i18n("Proxy username is required when a password is supplied.").to_owned();
                cx.notify();
                return;
            };
            let spec = profile.proxy.clone();
            self.proxy_state.session_proxy_save_seq =
                self.proxy_state.session_proxy_save_seq.wrapping_add(1);
            let seq = self.proxy_state.session_proxy_save_seq;
            self.status_message = i18n("Saving password to system credential store...").to_owned();
            cx.notify();
            let mut profile = profile;
            let editing_defaults = self.draft_state.editing_defaults;
            let previous = previous.clone();
            cx.spawn(async move |weak, cx| {
                let save_spec = spec.clone();
                let save_user = username.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        term_core::proxy::save_session_password(
                            &save_spec,
                            &save_user,
                            Zeroizing::new(proxy_password),
                        )
                    })
                    .await;
                let _ = weak.update(cx, |wb, wcx| {
                    if wb.proxy_state.session_proxy_save_seq != seq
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
                            wb.status_message = i18n(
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
                                let _ = term_core::proxy::delete_session_password(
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
            self.draft_state.editing_defaults,
            previous,
            cx,
        );
        cx.notify();
    }

    fn finish_session_draft(
        &mut self,
        profile: ConnectionProfile,
        initial_password: Option<Zeroizing<String>>,
        jump_passwords: Vec<term_core::SshJumpPassword>,
        editing_defaults: bool,
        previous: Option<ConnectionProfile>,
        cx: &mut Context<Self>,
    ) {
        if editing_defaults {
            let mut template = profile;
            template.id = "default-session-template".into();
            template.folder_id = None;
            template.favorite = false;
            self.default_ssh_port = if self.draft_state.draft_transport == TransportKind::Ssh {
                self.draft_state.draft_session_port
            } else {
                self.draft_state.draft_default_ssh_port
            };
            self.default_shell = if self.draft_state.draft_transport == TransportKind::Local {
                self.draft_state.draft_session_host.trim().to_owned()
            } else {
                self.draft_state.draft_default_shell.trim().to_owned()
            };
            self.default_session = Some(template);
            self.close_modal_window(cx);
            self.status_message =
                i18n("Default session settings saved; running sessions are unchanged.").to_owned();
            self.persist_workspaces(cx);
        } else if let Some(old) = previous {
            self.replace_explorer_profile(cx, profile.clone());
            self.set_profile_on_open_tabs(&profile, Some(&old.name), cx);
            self.close_modal_window(cx);
            self.status_message = "Session settings saved; running terminals are unaffected".into();
            self.persist_workspaces(cx);
        } else {
            let save_only = self.draft_state.saving_as_profile.is_some();
            self.add_explorer_profile(cx, profile.clone());
            self.close_modal_window(cx);
            if save_only {
                self.status_message =
                    i18n("Session copy saved; running sessions are unchanged.").to_owned();
            } else {
                self.spawn_tab_from_profile_with_credentials(
                    profile,
                    initial_password,
                    jump_passwords,
                    cx,
                );
            }
            self.persist_workspaces(cx);
        }
        cx.notify();
    }
}
