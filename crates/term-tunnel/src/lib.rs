//! Tunnels panel crate: configuration model, runtime state, GPUI component and
//! host contract.
//!
//! The panel entity owns tunnel configs and runtime handles; application
//! services (SSH leases, explorer profiles, dialogs, persistence) are reached
//! through the minimal [`Host`] trait.

mod dialog;
mod model;
mod view;

pub use dialog::{DialogHost, TunnelField, render_tunnel_dialog_body};
pub use model::*;

use gpui::{App, Context, FocusHandle, Focusable};
use std::rc::Rc;
use term_core::{ConnectionProfile, SharedSshLease, tunnel};
use term_i18n::i18n;
use term_panel_api::{PANEL_STATE_SETTINGS, PanelState};
use term_theme::MetroTheme;

/// Minimal host contract the application implements for the Tunnels panel.
pub trait Host {
    fn theme(&self, cx: &App) -> MetroTheme;
    fn is_locked(&self, cx: &App) -> bool;
    fn ssh_leases(&self, cx: &App) -> Vec<(ConnectionProfile, SharedSshLease)>;
    fn selected_ssh_session(
        &self,
        selected_tab: Option<&str>,
        cx: &App,
    ) -> Option<(ConnectionProfile, SharedSshLease)>;
    fn saved_matching_profile(
        &self,
        expected: &ConnectionProfile,
        cx: &App,
    ) -> Option<ConnectionProfile>;
    fn has_tab_matching(&self, profile: &ConnectionProfile, cx: &App) -> bool;
    fn spawn_profile_tab(&self, profile: ConnectionProfile, cx: &mut App);
    fn persist_configs(&self, configs: Vec<Config>, cx: &mut App);
    fn open_tunnels_dialog(&self, cx: &mut App);
}

/// Standalone Tunnels panel component. Owned by the application as a GPUI entity.
pub struct Panel {
    pub(crate) state: State,
    pub(crate) host: Rc<dyn Host>,
    pub(crate) focus_handle: FocusHandle,
}

impl Panel {
    #[must_use]
    pub fn new(host: Rc<dyn Host>, cx: &mut Context<Self>) -> Self {
        Self {
            state: State::default(),
            host,
            focus_handle: cx.focus_handle(),
        }
    }

    #[must_use]
    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut State {
        &mut self.state
    }

    #[must_use]
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    #[must_use]
    pub fn tunnel_editing(&self) -> bool {
        self.state.edit_id.is_some()
    }

    #[must_use]
    pub fn edit_id(&self) -> Option<&str> {
        self.state.edit_id.as_deref()
    }

    #[must_use]
    pub fn configs(&self) -> &[Config] {
        &self.state.configs
    }

    #[must_use]
    pub fn error_message(&self) -> &str {
        &self.state.error
    }

    #[must_use]
    pub fn saved_configs(&self) -> Vec<Config> {
        self.state.saved()
    }

    #[must_use]
    pub fn draft(&self) -> &Draft {
        &self.state.draft
    }

    pub fn draft_mut(&mut self) -> &mut Draft {
        &mut self.state.draft
    }

    /// Settings snapshot using the historical `tunnels` field name.
    #[must_use]
    pub fn snapshot(&self) -> PanelState {
        PanelState::from_fragments(
            None,
            None,
            Some(serde_json::json!({ "tunnels": self.state.saved() })),
        )
    }

    /// Restore global tunnel settings; missing or invalid fragments fall back
    /// to defaults with a logged warning.
    pub fn restore(&mut self, state: &PanelState) {
        if state.is_null() {
            return;
        }
        let Some(settings) = state.fragment(PANEL_STATE_SETTINGS) else {
            return;
        };
        let Some(raw) = settings.get("tunnels") else {
            return;
        };
        match serde_json::from_value::<Vec<Config>>(raw.clone()) {
            Ok(configs) if State::validate_saved(&configs) => self.state.restore(configs),
            Ok(_) => {
                log::warn!("saved tunnels are invalid; using defaults");
                self.state.restore(Vec::new());
            }
            Err(err) => {
                log::warn!("could not read saved tunnels: {err}");
                self.state.restore(Vec::new());
            }
        }
    }

    pub fn save_tunnel_draft(&mut self, cx: &mut Context<Self>) {
        if self.host.is_locked(&*cx) {
            return;
        }
        let editing = self.state.edit_id.clone();
        let (id, profile) = if let Some(id) = &editing {
            if self.state.runs.contains_key(id) {
                self.state.error = i18n("Stop the tunnel before editing it.").to_string();
                cx.notify();
                return;
            }
            let Some(original) = self.state.configs.iter().find(|config| &config.id == id) else {
                return;
            };
            (id.clone(), original.profile.clone())
        } else {
            if self.state.configs.len() >= MAX_TUNNELS {
                self.state.error = i18n("Tunnel limit reached.").to_string();
                cx.notify();
                return;
            }
            let draft = self.state.draft.clone();
            let Some((profile, _lease)) = self
                .host
                .selected_ssh_session(draft.session_tab.as_deref(), &*cx)
            else {
                self.state.error = i18n("Select a connected SSH tab first.").to_string();
                cx.notify();
                return;
            };
            (self.state.next_id(), profile)
        };
        let draft = &self.state.draft;
        let bind_host = draft.bind_host.trim();
        let bind_host = if bind_host.is_empty() {
            "127.0.0.1"
        } else {
            bind_host
        };
        let bind_port_raw = draft.bind_port.trim();
        let bind_port = if bind_port_raw.is_empty() || bind_port_raw.eq_ignore_ascii_case("auto") {
            "0"
        } else {
            bind_port_raw
        };
        let bind = format!("{bind_host}:{bind_port}");
        let target_host = draft.target_host.trim();
        let target_host = if target_host.is_empty() {
            "localhost"
        } else {
            target_host
        };
        let target = format!("{target_host}:{}", draft.target_port.trim());
        let name = if draft.name.trim().is_empty() {
            draft_auto_name(draft)
        } else {
            draft.name.trim().to_string()
        };
        let config = Config {
            id: id.clone(),
            name,
            bind,
            target,
            kind: draft.kind,
            auto_start: draft.auto_start,
            profile,
        };
        if let Err(error) = config.validate() {
            self.state.error = i18n(error).to_string();
            cx.notify();
            return;
        }
        if editing.is_some() {
            let Some(old) = self.state.configs.iter_mut().find(|c| c.id == id) else {
                return;
            };
            *old = config;
        } else {
            self.state.configs.push(config);
        }
        self.state.edit_id = None;
        self.state.error.clear();
        self.state.draft = Draft::default();
        self.host
            .persist_configs(self.state.configs.clone(), &mut *cx);
        self.start_tunnel(&id, cx);
        cx.notify();
    }

    pub fn edit_tunnel(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.host.is_locked(&*cx) || self.state.runs.contains_key(id) {
            return;
        }
        let Some(config) = self.state.configs.iter().find(|c| c.id == id).cloned() else {
            return;
        };
        let (bind_host, bind_port) = split_host_port(&config.bind);
        let (target_host, target_port) = split_host_port(&config.target);
        let draft = Draft {
            name: config.name.clone(),
            bind_host,
            bind_port,
            target_host,
            target_port,
            session_tab: None,
            kind: config.kind,
            auto_start: config.auto_start,
        };
        self.state.edit_id = Some(id.to_string());
        self.state.error.clear();
        self.state.draft = draft;
        cx.notify();
    }

    pub fn cancel_tunnel_edit(&mut self, cx: &mut Context<Self>) {
        self.state.edit_id = None;
        self.state.error.clear();
        self.state.draft = Draft::default();
        cx.notify();
    }

    pub fn start_tunnel(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.host.is_locked(&*cx) || self.state.runs.contains_key(id) {
            return;
        }
        let Some(config) = self.state.configs.iter().find(|c| c.id == id).cloned() else {
            return;
        };
        let Some(lease) = self.matching_lease(&config, cx) else {
            self.state.error =
                i18n("Open the matching SSH session before starting this tunnel.").to_string();
            cx.notify();
            return;
        };
        self.start_tunnel_with_lease(id, lease, cx);
    }

    pub fn start_tunnel_with_lease(
        &mut self,
        id: &str,
        lease: SharedSshLease,
        cx: &mut Context<Self>,
    ) {
        if self.host.is_locked(&*cx) || self.state.runs.contains_key(id) || !lease.is_current() {
            return;
        }
        let Some(config) = self.state.configs.iter().find(|c| c.id == id) else {
            return;
        };
        let parsed = match config.validate() {
            Ok(parsed) => parsed,
            Err(error) => {
                self.state.error = i18n(error).to_string();
                cx.notify();
                return;
            }
        };
        let handle = match parsed {
            Parsed::Local(bind, kind) => tunnel::start_local(lease.clone(), bind, kind),
            Parsed::Remote(port, host, target_port) => {
                tunnel::start_remote_to(lease.clone(), port, host, target_port)
            }
        };
        self.state.attempts.insert(id.to_string(), lease);
        self.state.runs.insert(
            id.to_string(),
            Run {
                handle,
                phase: Phase::Starting,
                error: None,
            },
        );
        self.state.error.clear();
        cx.notify();
    }

    pub fn stop_tunnel(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.host.is_locked(&*cx) {
            return;
        }
        if let Some(run) = self.state.runs.get_mut(id) {
            run.handle.stop();
            run.phase = Phase::Stopping;
            cx.notify();
        }
    }

    pub fn delete_tunnel(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.host.is_locked(&*cx) || self.state.runs.contains_key(id) {
            return;
        }
        self.state.configs.retain(|c| c.id != id);
        if self.state.edit_id.as_deref() == Some(id) {
            self.state.edit_id = None;
            self.state.draft = Draft::default();
        }
        self.state.attempts.remove(id);
        self.state.launch_pending.remove(id);
        self.state.error.clear();
        self.host
            .persist_configs(self.state.configs.clone(), &mut *cx);
        cx.notify();
    }

    fn matching_lease(&self, config: &Config, cx: &App) -> Option<SharedSshLease> {
        self.host
            .ssh_leases(cx)
            .into_iter()
            .find(|(profile, _)| same_identity(profile, &config.profile))
            .map(|(_, lease)| lease)
    }

    /// Poll running tunnel channels and process pending auto-starts. Returns
    /// true when state changed or tunnels remain active.
    pub fn poll_tunnels(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        let ids: Vec<_> = self.state.runs.keys().cloned().collect();
        for id in ids {
            let Some(run) = self.state.runs.get_mut(&id) else {
                continue;
            };
            if let Ok(result) = run.handle.ready.try_recv() {
                match result {
                    Ok(address) => {
                        if !matches!(run.phase, Phase::Stopping) {
                            run.phase = Phase::Running(address);
                        }
                    }
                    Err(error) => run.error = Some(error),
                }
                changed = true;
            }
            if let Ok(result) = run.handle.finished.try_recv() {
                if let Err(error) = result {
                    run.error = Some(error);
                }
                if let Some(error) = run.error.take() {
                    let name = self
                        .state
                        .configs
                        .iter()
                        .find(|c| c.id == id)
                        .map_or(id.as_str(), |c| c.name.as_str());
                    self.state.error = format!("{} ({name}): {error}", i18n("Tunnel error"));
                }
                self.state.runs.remove(&id);
                changed = true;
            }
        }
        self.state.attempts.retain(|_, lease| lease.is_current());
        if self.host.is_locked(&*cx) {
            return changed;
        }
        let launch: Vec<_> = self
            .state
            .configs
            .iter()
            .filter(|c| self.state.launch_pending.contains(&c.id))
            .cloned()
            .collect();
        for config in launch {
            self.state.launch_pending.remove(&config.id);
            let exists = self.host.has_tab_matching(&config.profile, &*cx);
            if !exists {
                if let Some(profile) = self.host.saved_matching_profile(&config.profile, &*cx) {
                    self.host.spawn_profile_tab(profile, &mut *cx);
                } else {
                    self.state.error =
                        i18n("Auto-start skipped: the saved SSH profile changed or was removed.")
                            .to_string();
                }
                changed = true;
            }
        }
        let auto: Vec<_> = self
            .state
            .configs
            .iter()
            .filter(|c| {
                c.auto_start
                    && !self.state.runs.contains_key(&c.id)
                    && !self.state.attempts.contains_key(&c.id)
            })
            .cloned()
            .collect();
        for config in auto {
            if let Some(lease) = self.matching_lease(&config, cx) {
                self.start_tunnel_with_lease(&config.id, lease, cx);
                changed = true;
            }
        }
        changed || !self.state.runs.is_empty()
    }
}

impl Focusable for Panel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use term_core::TransportKind;

    #[derive(Default)]
    struct FakeHost {
        configs: RefCell<Vec<Config>>,
        persisted: RefCell<Vec<Config>>,
    }

    impl Host for FakeHost {
        fn theme(&self, _cx: &App) -> MetroTheme {
            MetroTheme::for_mode(term_theme::MetroThemeMode::Dark)
        }
        fn is_locked(&self, _cx: &App) -> bool {
            false
        }
        fn ssh_leases(&self, _cx: &App) -> Vec<(ConnectionProfile, SharedSshLease)> {
            Vec::new()
        }
        fn selected_ssh_session(
            &self,
            _selected_tab: Option<&str>,
            _cx: &App,
        ) -> Option<(ConnectionProfile, SharedSshLease)> {
            None
        }
        fn saved_matching_profile(
            &self,
            _expected: &ConnectionProfile,
            _cx: &App,
        ) -> Option<ConnectionProfile> {
            None
        }
        fn has_tab_matching(&self, _profile: &ConnectionProfile, _cx: &App) -> bool {
            false
        }
        fn spawn_profile_tab(&self, _profile: ConnectionProfile, _cx: &mut App) {}
        fn persist_configs(&self, configs: Vec<Config>, _cx: &mut App) {
            *self.configs.borrow_mut() = configs.clone();
            *self.persisted.borrow_mut() = configs;
        }
        fn open_tunnels_dialog(&self, _cx: &mut App) {}
    }

    fn sample_config() -> Config {
        let mut profile = ConnectionProfile::local_default();
        profile.transport = TransportKind::Ssh;
        profile.host = "example.test".into();
        profile.port = 22;
        Config {
            id: "tunnel-1".into(),
            name: "fixture".into(),
            kind: Kind::Local,
            bind: "127.0.0.1:0".into(),
            target: "server.test:80".into(),
            auto_start: true,
            profile,
        }
    }

    #[test]
    fn fake_host_starts_empty() {
        let host = FakeHost::default();
        assert!(host.persisted.borrow().is_empty());
        let _: &dyn Host = &host;
    }

    #[test]
    fn snapshot_uses_existing_tunnels_field_name() {
        let state = State {
            configs: vec![sample_config()],
            ..State::default()
        };
        let panel_state = PanelState::from_fragments(
            None,
            None,
            Some(serde_json::json!({ "tunnels": state.saved() })),
        );
        let value = serde_json::to_value(&panel_state).unwrap();
        assert_eq!(
            value["settings"]["tunnels"][0]["name"],
            serde_json::json!("fixture")
        );
    }

    #[test]
    fn restore_reads_valid_settings_and_falls_back_on_invalid() {
        let config = sample_config();
        let state = PanelState::from_fragments(
            None,
            None,
            Some(serde_json::json!({ "tunnels": [config.clone()] })),
        );
        let mut restored = State::default();
        restored.restore(vec![config.clone()]);
        assert_eq!(restored.configs.len(), 1);
        assert!(restored.launch_pending.contains("tunnel-1"));

        let invalid = PanelState::from_fragments(
            None,
            None,
            Some(serde_json::json!({ "tunnels": [config, config] })),
        );
        let parsed = invalid
            .fragment(PANEL_STATE_SETTINGS)
            .and_then(|settings| settings.get("tunnels"))
            .and_then(|value| serde_json::from_value::<Vec<Config>>(value.clone()).ok());
        assert!(parsed.is_some_and(|configs| !State::validate_saved(&configs)));

        let malformed = PanelState::from_fragments(
            None,
            None,
            Some(serde_json::json!({ "tunnels": "not-an-array" })),
        );
        assert!(
            serde_json::from_value::<Vec<Config>>(
                malformed
                    .fragment(PANEL_STATE_SETTINGS)
                    .and_then(|settings| settings.get("tunnels"))
                    .cloned()
                    .unwrap_or_default()
            )
            .is_err()
        );
        assert!(state.fragment(PANEL_STATE_SETTINGS).is_some());
    }
}
