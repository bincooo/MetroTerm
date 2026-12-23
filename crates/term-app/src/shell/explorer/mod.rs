//! Application adapter for the Explorer panel crate: host services and shared
//! session-dialog helpers.
use super::*;
use term_core::ProxySpec;
#[cfg(test)]
use term_explorer::SessionFolder;
use term_explorer::{ExplorerTree, Host as ExplorerHost};

pub(in crate::shell) struct ExplorerHostAdapter {
    workbench: WeakEntity<Workbench>,
}

impl ExplorerHostAdapter {
    pub(in crate::shell) fn new(workbench: WeakEntity<Workbench>) -> Self {
        Self { workbench }
    }
}

impl ExplorerHost for ExplorerHostAdapter {
    fn theme(&self, cx: &App) -> MetroTheme {
        panel_host::theme(&self.workbench, cx)
    }

    fn is_locked(&self, cx: &App) -> bool {
        panel_host::is_locked(&self.workbench, cx)
    }

    fn active_profile_ids(&self, cx: &App) -> Vec<String> {
        self.workbench
            .upgrade()
            .map(|wb| {
                wb.read(cx)
                    .tabs
                    .iter()
                    .filter(|tab| tab.primary_view.read(cx).session.is_alive())
                    .map(|tab| tab.profile.id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn spawn_profile(&self, profile: ConnectionProfile, cx: &mut App) {
        if let Some(wb) = self.workbench.upgrade() {
            wb.update(cx, |wb, cx| wb.spawn_tab_from_profile(profile, cx));
        }
    }

    fn open_new_session_dialog(&self, cx: &mut App) {
        let Some(wb) = self.workbench.upgrade() else {
            return;
        };
        cx.defer(move |cx| {
            wb.update(cx, |wb, cx| {
                wb.open_modal_window(ActiveModal::NewSession, cx)
            });
        });
    }

    fn open_new_session_in_folder(&self, folder_id: Option<String>, local: bool, cx: &mut App) {
        let Some(wb) = self.workbench.upgrade() else {
            return;
        };
        cx.defer(move |cx| {
            wb.update(cx, |wb, cx| {
                wb.draft_state.editing_profile_id = None;
                wb.draft_state.editing_defaults = false;
                wb.reset_session_draft();
                wb.draft_state.draft_parent_folder = folder_id;
                if local {
                    wb.draft_state.draft_transport = TransportKind::Local;
                    wb.draft_state.draft_session_host =
                        ConnectionProfile::local_default().shell.unwrap_or_default();
                }
                wb.status_message.clear();
                wb.open_modal_window(ActiveModal::NewSession, cx);
            });
        });
    }

    fn open_profile_properties(&self, profile: ConnectionProfile, cx: &mut App) {
        let Some(wb) = self.workbench.upgrade() else {
            return;
        };
        cx.defer(move |cx| {
            wb.update(cx, |wb, cx| {
                wb.draft_state.editing_defaults = false;
                wb.draft_state.editing_profile_id = Some(profile.id.clone());
                wb.populate_session_draft(&profile);
                wb.status_message.clear();
                wb.open_modal_window(ActiveModal::NewSession, cx);
            });
        });
    }

    fn sync_profile_on_open_tabs(
        &self,
        profile: &ConnectionProfile,
        old_name: Option<&str>,
        cx: &mut App,
    ) {
        if let Some(wb) = self.workbench.upgrade() {
            let profile = profile.clone();
            let old_name = old_name.map(str::to_owned);
            wb.update(cx, |wb, cx| {
                wb.set_profile_on_open_tabs(&profile, old_name.as_deref(), cx)
            });
        }
    }

    fn set_status(&self, cx: &mut App, message: String) {
        panel_host::set_status(&self.workbench, cx, message);
    }

    fn persist(&self, cx: &mut App) {
        let Some(wb) = self.workbench.upgrade() else {
            return;
        };
        cx.defer(move |cx| {
            wb.update(cx, |wb, cx| {
                wb.persist_workspaces(cx);
                cx.notify();
            });
        });
    }

    fn open_context_popup(&self, window: &mut Window, cx: &mut App) {
        let Some(wb) = self.workbench.upgrade() else {
            return;
        };
        window.defer(cx, move |window, cx| {
            wb.update(cx, |wb, cx| {
                term_ui::dismiss_metro_tooltips(cx);
                wb.close_popovers();
                wb.active_popover = Some(FloatingPopover::ExplorerContext);
                wb.bump_menu_anim();
                wb.show_workbench_popup(FloatingPopover::ExplorerContext, window, cx);
                cx.notify();
            });
        });
    }

    fn close_popovers(&self, cx: &mut App) {
        panel_host::close_popovers(&self.workbench, cx);
    }

    fn focus_terminal(&self, window: &mut Window, cx: &mut App) {
        if let Some(wb) = self.workbench.upgrade() {
            wb.update(cx, |wb, cx| {
                if let Some(tab) = wb.tabs.get(wb.active_tab_idx) {
                    let focus = tab.primary_view.read(cx).focus_handle.clone();
                    window.focus(&focus, cx);
                } else {
                    window.focus(&wb.focus_handle, cx);
                }
            });
        }
    }
}

impl Workbench {
    /// Watch the docked panels' focus so their stale active-field flags are
    /// cleared when a panel loses window focus or the window loses OS focus.
    /// Text and selection data survive the blur.
    pub fn observe_panel_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let explorer_focus = self.explorer_panel.read(cx).focus_handle();
        cx.on_blur(&explorer_focus, window, |this, _window, cx| {
            this.clear_explorer_field(cx);
        })
        .detach();
        let sender_focus = self.sender_panel.read(cx).focus_handle();
        cx.on_blur(&sender_focus, window, |this, _window, cx| {
            this.clear_sender_field(cx);
        })
        .detach();
        let files_focus = self.files_panel.read(cx).focus_handle();
        cx.on_blur(&files_focus, window, |this, _window, cx| {
            this.clear_files_field(cx);
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.clear_explorer_field(cx);
                this.clear_sender_field(cx);
                this.clear_files_field(cx);
            }
        })
        .detach();
    }

    /// Clear a stale Explorer active field, notifying the panel and shell.
    fn clear_explorer_field(&mut self, cx: &mut Context<Self>) {
        let cleared = self.explorer_panel.update(cx, |panel, pcx| {
            let cleared = panel.clear_stale_field();
            if cleared {
                pcx.notify();
            }
            cleared
        });
        if cleared {
            cx.notify();
        }
    }

    pub(in crate::shell) fn explorer_tree<'a>(&self, cx: &'a App) -> &'a ExplorerTree {
        self.explorer_panel.read(cx).tree()
    }

    pub(in crate::shell) fn explorer_folder_chain(
        &self,
        cx: &App,
        folder_id: Option<&str>,
    ) -> Vec<String> {
        self.explorer_tree(cx).folder_chain(folder_id)
    }

    pub(in crate::shell) fn explorer_fresh_id(&self, cx: &App, prefix: &str) -> String {
        self.explorer_tree(cx).fresh_id(prefix)
    }

    pub(in crate::shell) fn explorer_profile(
        &self,
        cx: &App,
        id: &str,
    ) -> Option<ConnectionProfile> {
        self.explorer_tree(cx)
            .profiles
            .iter()
            .find(|p| p.id == id)
            .cloned()
    }

    pub(in crate::shell) fn explorer_folder_exists(&self, cx: &App, id: &str) -> bool {
        self.explorer_tree(cx).folders.iter().any(|f| f.id == id)
    }

    pub(in crate::shell) fn explorer_picker_rows(
        &self,
        cx: &App,
        folded: &HashSet<Option<String>>,
    ) -> Vec<FolderPickerRow> {
        self.explorer_tree(cx).folder_picker_rows(folded)
    }

    pub(in crate::shell) fn explorer_dialog_open(&self, cx: &App) -> bool {
        self.explorer_panel.read(cx).dialog_open()
    }

    pub(in crate::shell) fn add_explorer_profile(
        &mut self,
        cx: &mut Context<Self>,
        profile: ConnectionProfile,
    ) {
        self.explorer_panel
            .update(cx, |panel, pcx| panel.add_profile(profile, pcx));
    }

    pub(in crate::shell) fn replace_explorer_profile(
        &mut self,
        cx: &mut Context<Self>,
        profile: ConnectionProfile,
    ) {
        self.explorer_panel
            .update(cx, |panel, pcx| panel.replace_profile(profile, pcx));
    }

    #[cfg(test)]
    pub(in crate::shell) fn push_explorer_folder(
        &mut self,
        cx: &mut Context<Self>,
        folder: SessionFolder,
    ) {
        self.explorer_panel
            .update(cx, |panel, pcx| panel.push_folder(folder, pcx));
    }

    #[cfg(test)]
    pub(in crate::shell) fn push_explorer_profile(
        &mut self,
        cx: &mut Context<Self>,
        profile: ConnectionProfile,
    ) {
        self.explorer_panel
            .update(cx, |panel, pcx| panel.push_profile(profile, pcx));
    }

    pub(in crate::shell) fn populate_session_draft(&mut self, profile: &ConnectionProfile) {
        self.draft_state.draft_parent_folder = profile.folder_id.clone();
        self.draft_state.draft_session_name = profile.name.clone();
        self.draft_state.draft_transport = profile.transport;
        self.draft_state.draft_session_host = if profile.transport == TransportKind::Local {
            profile.shell.clone().unwrap_or_default()
        } else {
            profile.host.clone()
        };
        self.draft_state.draft_session_term = profile.term.clone().unwrap_or_default();
        self.draft_state.draft_session_user = profile.username.clone();
        self.draft_state.draft_ssh_jumps = profile.ssh_jumps.clone();
        self.draft_state.draft_jump_passwords.clear();
        self.draft_state.draft_identity_file =
            profile.ssh_identity_file.clone().unwrap_or_default();
        self.draft_state.draft_ssh_password.zeroize();
        self.draft_state.draft_ssh_remember_password = profile.ssh_remember_password;
        self.draft_state.draft_session_port = if profile.port == 0 { 22 } else { profile.port };
        self.draft_state.draft_local_echo = profile.local_echo;
        self.draft_state.draft_sftp_enabled = profile.sftp_enabled;
        self.draft_state.draft_serial = profile.serial.clone();
        (
            self.proxy_state.draft_proxy_kind,
            self.proxy_state.draft_proxy_host,
            self.proxy_state.draft_proxy_port,
        ) = if profile.use_global_proxy {
            (ProxyKind::Global, String::new(), 1080)
        } else if !profile.ssh_jumps.is_empty() && profile.proxy == ProxySpec::None {
            (ProxyKind::JumpHost, String::new(), 1080)
        } else {
            match &profile.proxy {
                ProxySpec::None => (ProxyKind::None, String::new(), 1080),
                ProxySpec::Socks5 { host, port } => (ProxyKind::Socks5, host.clone(), *port),
                ProxySpec::HttpConnect { host, port } => {
                    (ProxyKind::HttpConnect, host.clone(), *port)
                }
            }
        };
        self.proxy_state.draft_proxy_username = profile.proxy_username.clone().unwrap_or_default();
        self.draft_session_proxy_remember = profile.proxy_credential_id.is_some();
        self.proxy_state.draft_session_proxy_credential_id = profile.proxy_credential_id.clone();
        self.draft_state.draft_ssh_auth = profile.ssh_auth;
    }

    pub(in crate::shell) fn show_profile_properties(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(profile) = self.explorer_profile(cx, id) else {
            return;
        };
        self.draft_state.editing_defaults = false;
        self.draft_state.editing_profile_id = Some(profile.id.clone());
        self.populate_session_draft(&profile);
        self.status_message.clear();
        self.open_modal_window(ActiveModal::NewSession, cx);
    }

    pub(in crate::shell) fn toggle_profile_favorite(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_string();
        self.explorer_panel
            .update(cx, |panel, pcx| panel.toggle_profile_favorite(&id, pcx));
    }
}
