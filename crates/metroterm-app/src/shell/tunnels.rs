//! Desktop tunnel configuration, lifecycle, and connection-generation isolation.
use super::*;
use metroterm_session::{
    SharedSshLease,
    tunnel::{self, LocalKind, TunnelHandle},
};
use std::net::SocketAddr;

const MAX_TUNNELS: usize = 64;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::shell) enum Kind {
    #[default]
    Local,
    Remote,
    Dynamic,
}
impl Kind {
    #[allow(dead_code)]
    fn label(self) -> &'static str {
        match self {
            Self::Local => "Local",
            Self::Remote => "Remote",
            Self::Dynamic => "Dynamic",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in crate::shell) struct Config {
    id: String,
    name: String,
    kind: Kind,
    bind: String,
    target: String,
    auto_start: bool,
    profile: ConnectionProfile,
}
#[derive(Default)]
pub(in crate::shell) struct State {
    configs: Vec<Config>,
    runs: HashMap<String, Run>,
    attempts: HashMap<String, SharedSshLease>,
    launch_pending: HashSet<String>,
    pub(in crate::shell) draft: Draft,
    edit_id: Option<String>,
    error: String,
}
struct Run {
    handle: TunnelHandle,
    phase: Phase,
    error: Option<String>,
}
#[derive(Clone, Debug)]
enum Phase {
    Starting,
    Running(#[allow(dead_code)] SocketAddr),
    Stopping,
}
fn split_host_port(value: &str) -> (String, String) {
    match value.rsplit_once(':') {
        Some((host, port)) => (host.to_owned(), port.to_owned()),
        None => (value.to_owned(), String::new()),
    }
}

fn draft_auto_name(draft: &Draft) -> String {
    let bind_host = draft.bind_host.trim();
    let bind_host = if bind_host.is_empty() {
        "127.0.0.1"
    } else {
        bind_host
    };
    let bind_port = draft.bind_port.trim();
    let bind_port = if bind_port.is_empty() || bind_port.eq_ignore_ascii_case("auto") {
        "auto"
    } else {
        bind_port
    };
    let target_host = draft.target_host.trim();
    let target_port = draft.target_port.trim();
    let target = if target_host.is_empty() && target_port.is_empty() {
        "?:?".to_owned()
    } else {
        format!(
            "{}:{target_port}",
            if target_host.is_empty() {
                "?"
            } else {
                target_host
            }
        )
    };
    let auto = format!("{bind_host}:{bind_port} - {target}");
    auto.chars().take(128).collect()
}

pub(in crate::shell) struct Draft {
    pub(in crate::shell) name: String,
    pub(in crate::shell) bind_host: String,
    pub(in crate::shell) bind_port: String,
    pub(in crate::shell) target_host: String,
    pub(in crate::shell) target_port: String,
    pub(in crate::shell) session_tab: Option<String>,
    kind: Kind,
    auto_start: bool,
}
impl Default for Draft {
    fn default() -> Self {
        Self {
            name: String::new(),
            bind_host: String::new(),
            bind_port: String::new(),
            target_host: String::new(),
            target_port: String::new(),
            session_tab: None,
            kind: Kind::Local,
            auto_start: false,
        }
    }
}
enum Parsed {
    Local(SocketAddr, LocalKind),
    Remote(u16, String, u16),
}
fn same_identity(a: &ConnectionProfile, b: &ConnectionProfile) -> bool {
    a.transport == TransportKind::Ssh
        && b.transport == TransportKind::Ssh
        && a.id == b.id
        && a.host == b.host
        && a.port == b.port
        && a.username == b.username
        && a.proxy == b.proxy
        && a.proxy_username == b.proxy_username
        && a.use_global_proxy == b.use_global_proxy
        && a.global_proxy_credential_id == b.global_proxy_credential_id
        && a.ssh_auth == b.ssh_auth
        && a.ssh_identity_file == b.ssh_identity_file
        && a.ssh_jumps == b.ssh_jumps
}
fn target_host(value: &str) -> Result<(String, u16), &'static str> {
    let (host, port) = value.rsplit_once(':').ok_or("Target must be host:port")?;
    let host = if host.starts_with('[') && host.ends_with(']') {
        &host[1..host.len() - 1]
    } else {
        host
    };
    let port = port.parse::<u16>().map_err(|_| "Invalid target port")?;
    if host.is_empty()
        || host.len() > 255
        || host.chars().any(|c| c.is_control() || c.is_whitespace())
        || port == 0
    {
        return Err("Invalid target host or port");
    }
    if host.contains(':') && host.parse::<std::net::Ipv6Addr>().is_err() {
        return Err("Invalid IPv6 target");
    }
    Ok((host.to_owned(), port))
}
impl Config {
    fn validate(&self) -> Result<Parsed, &'static str> {
        if self.id.is_empty()
            || self.id.len() > 100
            || self.name.trim().is_empty()
            || self.name.len() > 128
            || self.name.chars().any(char::is_control)
            || self.profile.transport != TransportKind::Ssh
            || self.profile.id.is_empty()
        {
            return Err("Invalid tunnel name or SSH session");
        }
        if self.bind.len() > 256 || self.target.len() > 512 {
            return Err("Invalid target host or port");
        }
        let bind: SocketAddr = self
            .bind
            .parse()
            .map_err(|_| "Bind must be a numeric loopback address and port")?;
        if !bind.ip().is_loopback() {
            return Err("Bind must be a loopback address");
        }
        match self.kind {
            Kind::Dynamic => Ok(Parsed::Local(bind, LocalKind::Dynamic)),
            Kind::Local => {
                let (host, port) = target_host(&self.target)?;
                Ok(Parsed::Local(bind, LocalKind::Fixed { host, port }))
            }
            Kind::Remote => {
                if bind.ip() != std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
                    || bind.port() == 0
                {
                    return Err("Remote bind must be 127.0.0.1 with a nonzero port");
                }
                let (host, port) = target_host(&self.target)?;
                Ok(Parsed::Remote(bind.port(), host, port))
            }
        }
    }
}
impl State {
    pub(in crate::shell) fn saved(&self) -> Vec<Config> {
        self.configs.clone()
    }
    pub(in crate::shell) fn validate_saved(configs: &[Config]) -> bool {
        let mut ids = HashSet::new();
        configs.len() <= MAX_TUNNELS
            && configs
                .iter()
                .all(|c| c.validate().is_ok() && ids.insert(&c.id))
    }
    pub(in crate::shell) fn restore(&mut self, configs: Vec<Config>) {
        self.launch_pending = configs
            .iter()
            .filter(|c| c.auto_start)
            .map(|c| c.id.clone())
            .collect();
        self.configs = configs;
    }
    fn next_id(&self) -> String {
        (1..)
            .map(|n| format!("tunnel-{n}"))
            .find(|id| self.configs.iter().all(|c| &c.id != id) && !self.runs.contains_key(id))
            .expect("available tunnel id")
    }

    pub(in crate::shell) fn tunnel_editing(&self) -> bool {
        self.edit_id.is_some()
    }
}
impl Workbench {
    pub(in crate::shell) fn tunnel_draft_is_dynamic(&self) -> bool {
        self.tunnels.draft.kind == Kind::Dynamic
    }

    fn tunnel_leases(&self, cx: &App) -> Vec<(ConnectionProfile, SharedSshLease)> {
        self.all_tabs()
            .filter_map(|tab| {
                let session = &tab.primary_view.read(cx).session;
                let lease = session.shared_ssh()?;
                lease.is_current().then(|| (session.profile.clone(), lease))
            })
            .collect()
    }
    fn saved_matching_profile(&self, expected: &ConnectionProfile) -> Option<ConnectionProfile> {
        let profile = self
            .explorer
            .profiles
            .iter()
            .find(|profile| profile.id == expected.id)?
            .clone();
        let mut effective = profile.clone();
        if effective.use_global_proxy {
            if self.global_proxy == ProxySpec::None {
                return None;
            }
            effective.proxy = self.global_proxy.clone();
            effective.proxy_username = self.global_proxy_username.clone();
            effective.global_proxy_credential_id = self.global_proxy_credential_id.clone();
        }
        same_identity(&effective, expected).then_some(profile)
    }
    fn matching_lease(&self, config: &Config, cx: &App) -> Option<SharedSshLease> {
        self.tunnel_leases(cx)
            .into_iter()
            .find(|(profile, _)| same_identity(profile, &config.profile))
            .map(|(_, lease)| lease)
    }
    fn save_tunnel_draft(&mut self, cx: &mut Context<Self>) {
        if self.lock_view.is_some() {
            return;
        }
        let editing = self.tunnels.edit_id.clone();
        let (id, profile) = if let Some(id) = &editing {
            if self.tunnels.runs.contains_key(id) {
                self.tunnels.error = tr("Stop the tunnel before editing it.").into();
                cx.notify();
                return;
            }
            let Some(original) = self.tunnels.configs.iter().find(|config| &config.id == id) else {
                return;
            };
            (id.clone(), original.profile.clone())
        } else {
            if self.tunnels.configs.len() >= MAX_TUNNELS {
                self.tunnels.error = tr("Tunnel limit reached.").into();
                cx.notify();
                return;
            }
            let selected = self.tunnels.draft.session_tab.clone();
            let tab = selected
                .and_then(|sid| self.tabs.iter().position(|tab| tab.id == sid))
                .or(Some(self.active_tab_idx))
                .and_then(|idx| self.tabs.get(idx))
                .filter(|tab| tab.profile.transport == TransportKind::Ssh);
            let Some(tab) = tab else {
                self.tunnels.error = tr("Select a connected SSH tab first.").into();
                cx.notify();
                return;
            };
            let session = &tab.primary_view.read(cx).session;
            if !session.shared_ssh().is_some_and(|lease| lease.is_current()) {
                self.tunnels.error = tr("Select a connected SSH tab first.").into();
                cx.notify();
                return;
            }
            (self.tunnels.next_id(), session.profile.clone())
        };
        let draft = &self.tunnels.draft;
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
            draft.name.trim().to_owned()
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
            self.tunnels.error = tr(error).to_owned();
            cx.notify();
            return;
        }
        if editing.is_some() {
            let Some(old) = self.tunnels.configs.iter_mut().find(|c| c.id == id) else {
                return;
            };
            *old = config;
        } else {
            self.tunnels.configs.push(config);
        }
        self.tunnels.draft = Draft::default();
        self.tunnels.edit_id = None;
        self.tunnels.error.clear();
        self.persist_workspaces();
        self.start_tunnel(&id, cx);
    }
    fn edit_tunnel(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.lock_view.is_some() || self.tunnels.runs.contains_key(id) {
            return;
        }
        let Some(config) = self.tunnels.configs.iter().find(|c| c.id == id) else {
            return;
        };
        let (bind_host, bind_port) = split_host_port(&config.bind);
        let (target_host, target_port) = split_host_port(&config.target);
        self.tunnels.draft = Draft {
            name: config.name.clone(),
            bind_host,
            bind_port,
            target_host,
            target_port,
            session_tab: None,
            kind: config.kind,
            auto_start: config.auto_start,
        };
        self.tunnels.edit_id = Some(id.to_owned());
        self.tunnels.error.clear();
        cx.notify();
    }
    pub(in crate::shell) fn cancel_tunnel_edit(&mut self, cx: &mut Context<Self>) {
        self.tunnels.draft = Draft::default();
        self.tunnels.edit_id = None;
        self.tunnels.error.clear();
        cx.notify();
    }
    fn start_tunnel(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.lock_view.is_some() || self.tunnels.runs.contains_key(id) {
            return;
        }
        let Some(config) = self.tunnels.configs.iter().find(|c| c.id == id).cloned() else {
            return;
        };
        let Some(lease) = self.matching_lease(&config, cx) else {
            self.tunnels.error =
                tr("Open the matching SSH session before starting this tunnel.").into();
            cx.notify();
            return;
        };
        self.start_tunnel_with_lease(id, lease, cx);
    }
    fn start_tunnel_with_lease(&mut self, id: &str, lease: SharedSshLease, cx: &mut Context<Self>) {
        if self.lock_view.is_some() || self.tunnels.runs.contains_key(id) || !lease.is_current() {
            return;
        }
        let Some(config) = self.tunnels.configs.iter().find(|c| c.id == id) else {
            return;
        };
        let parsed = match config.validate() {
            Ok(p) => p,
            Err(e) => {
                self.tunnels.error = tr(e).to_owned();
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
        self.tunnels.attempts.insert(id.into(), lease);
        self.tunnels.runs.insert(
            id.into(),
            Run {
                handle,
                phase: Phase::Starting,
                error: None,
            },
        );
        self.tunnels.error.clear();
        cx.notify();
    }
    fn stop_tunnel(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.lock_view.is_some() {
            return;
        }
        if let Some(run) = self.tunnels.runs.get_mut(id) {
            run.handle.stop();
            run.phase = Phase::Stopping;
            cx.notify();
        }
    }
    fn delete_tunnel(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.lock_view.is_some() || self.tunnels.runs.contains_key(id) {
            return;
        }
        self.tunnels.configs.retain(|c| c.id != id);
        if self.tunnels.edit_id.as_deref() == Some(id) {
            self.tunnels.edit_id = None;
            self.tunnels.draft = Draft::default();
        }
        self.tunnels.attempts.remove(id);
        self.tunnels.launch_pending.remove(id);
        self.tunnels.error.clear();
        self.persist_workspaces();
        cx.notify();
    }
    pub(in crate::shell) fn poll_tunnels(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        let ids: Vec<_> = self.tunnels.runs.keys().cloned().collect();
        for id in ids {
            let Some(run) = self.tunnels.runs.get_mut(&id) else {
                continue;
            };
            if let Ok(result) = run.handle.ready.try_recv() {
                match result {
                    Ok(address) => {
                        if !matches!(run.phase, Phase::Stopping) {
                            run.phase = Phase::Running(address);
                        }
                    }
                    Err(e) => run.error = Some(e),
                }
                changed = true;
            }
            if let Ok(result) = run.handle.finished.try_recv() {
                if let Err(e) = result {
                    run.error = Some(e);
                }
                if let Some(error) = run.error.take() {
                    let name = self
                        .tunnels
                        .configs
                        .iter()
                        .find(|c| c.id == id)
                        .map_or(id.as_str(), |c| c.name.as_str());
                    self.tunnels.error = format!("{} ({name}): {error}", tr("Tunnel error"));
                }
                self.tunnels.runs.remove(&id);
                changed = true;
            }
        }
        self.tunnels.attempts.retain(|_, lease| lease.is_current());
        if self.lock_view.is_some() {
            return changed;
        }
        // Open saved sessions once on startup; never recreate a tab the user closed later.
        let launch: Vec<_> = self
            .tunnels
            .configs
            .iter()
            .filter(|c| self.tunnels.launch_pending.contains(&c.id))
            .cloned()
            .collect();
        for config in launch {
            self.tunnels.launch_pending.remove(&config.id);
            let exists = self.all_tabs().any(|tab| {
                same_identity(&tab.primary_view.read(cx).session.profile, &config.profile)
            });
            if !exists {
                if let Some(profile) = self.saved_matching_profile(&config.profile) {
                    self.spawn_tab_from_profile(profile, cx);
                } else {
                    self.tunnels.error =
                        tr("Auto-start skipped: the saved SSH profile changed or was removed.")
                            .to_owned();
                }
                changed = true;
            }
        }
        let auto: Vec<_> = self
            .tunnels
            .configs
            .iter()
            .filter(|c| {
                c.auto_start
                    && !self.tunnels.runs.contains_key(&c.id)
                    && !self.tunnels.attempts.contains_key(&c.id)
            })
            .cloned()
            .collect();
        for config in auto {
            if let Some(lease) = self.matching_lease(&config, cx) {
                self.start_tunnel_with_lease(&config.id, lease, cx);
                changed = true;
            }
        }
        changed || !self.tunnels.runs.is_empty()
    }
}

impl MetroDialogWindow {
    pub(in crate::shell) fn render_tunnels_dialog_body(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let wb = self.workbench.read(cx);
        let ui = wb.theme.ui;
        let draft = &wb.tunnels.draft;
        let name = draft.name.clone();
        let kind = draft.kind;
        let auto = draft.auto_start;
        let error = wb.tunnels.error.clone();
        let editing = wb.tunnels.edit_id.is_some();
        let ssh_tabs: Vec<(String, String)> = wb
            .tabs
            .iter()
            .filter(|tab| tab.profile.transport == TransportKind::Ssh)
            .map(|tab| (tab.id.clone(), tab.title.clone()))
            .collect();
        let selected_id = draft.session_tab.clone().or_else(|| {
            wb.tabs
                .get(wb.active_tab_idx)
                .filter(|tab| tab.profile.transport == TransportKind::Ssh)
                .map(|tab| tab.id.clone())
        });
        let session_value = if editing {
            wb.tunnels
                .edit_id
                .as_ref()
                .and_then(|id| wb.tunnels.configs.iter().find(|config| &config.id == id))
                .map(|config| config.profile.endpoint_summary())
                .unwrap_or_else(|| tr("No active SSH tab").to_owned())
        } else {
            selected_id
                .as_ref()
                .and_then(|sid| ssh_tabs.iter().find(|(id, _)| id == sid))
                .map(|(_, title)| title.clone())
                .unwrap_or_else(|| tr("No SSH sessions in Explorer").to_owned())
        };
        let name_placeholder = draft_auto_name(draft);
        let listen = draft.bind_host.clone();
        let listen_port = draft.bind_port.clone();
        let dest = draft.target_host.clone();
        let dest_port = draft.target_port.clone();
        let select_open = self.tunnel_session_select_open;
        let select_bounds = self.tunnel_session_select_bounds.clone();
        let help_first = tr(match kind {
            Kind::Local => "A port on this computer reaches a host through the SSH server. Like",
            Kind::Remote => "A port on the SSH server reaches a port on this computer. Like",
            Kind::Dynamic => {
                "Applications on this computer route their traffic through the SSH server. Like"
            }
        })
        .to_owned();
        let help_chip = match kind {
            Kind::Local => "ssh -L 0.0.0.1:host:port",
            Kind::Remote => "ssh -R 127.0.0.1:host:port",
            Kind::Dynamic => "ssh -D 0.0.0.1:1080",
        };
        let help_last = tr(match kind {
            Kind::Local => ". Only this computer can connect; listen on 0.0.0.0 to allow others.",
            Kind::Remote => ". Only the SSH server can reach the forwarded port.",
            Kind::Dynamic => ". Applications on this computer use the port above as a SOCKS proxy.",
        })
        .to_owned();
        create_dialog_body()
            .child(create_dialog_content().child(
                create_dialog_scroll_content("tunnels-scroll")
                    .track_scroll(&self.scroll_handle)
                    .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| {
                        this.dismiss_dialog_select_popups(cx);
                    }))
                    .gap(px(12.0))
                    .child(create_segmented_group(&ui).children(
                        [
                            (Kind::Local, "Local", "-L"),
                            (Kind::Remote, "Remote", "-R"),
                            (Kind::Dynamic, "Dynamic", "-D"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (choice, label, flag))| {
                            create_segmented_option(("tunnel-kind", i), kind == choice, true, &ui)
                                .on_click(cx.listener(move |this, _, _, dcx| {
                                    this.workbench.update(dcx, |wb, wcx| {
                                        wb.tunnels.draft.kind = choice;
                                        if choice == Kind::Dynamic
                                            && matches!(
                                                wb.active_input,
                                                ActiveTextInput::TunnelTarget
                                                    | ActiveTextInput::TunnelTargetPort
                                            )
                                        {
                                            wb.active_input = ActiveTextInput::TunnelBind;
                                        }
                                        wcx.notify();
                                    });
                                }))
                                .child(format!("{} {flag}", tr(label).to_uppercase()))
                        }),
                    ))
                    .child(
                        div().flex().gap(px(10.0))
                            .child(
                                div().flex_1().min_w_0().flex().flex_col().gap(px(6.0))
                                    .child(create_form_label(
                                        tr("Name (optional)").to_uppercase(),
                                        &ui,
                                    ))
                                    .child(self.session_text_field_with_placeholder(
                                        "tunnel-name",
                                        ActiveTextInput::TunnelName,
                                        name,
                                        &name_placeholder,
                                        &ui,
                                        cx,
                                    )),
                            )
                            .child(
                                div().w(px(180.0)).flex().flex_col().gap(px(6.0))
                                    .child(create_form_label(
                                        tr("SSH session").to_uppercase(),
                                        &ui,
                                    ))
                                    .child({
                                        let trigger = create_select_trigger(
                                            "tunnel-session-select",
                                            &ui,
                                            select_open,
                                        )
                                        .relative()
                                        .child(
                                            canvas(
                                                move |bounds, _, _| {
                                                    select_bounds.set(Some(bounds))
                                                },
                                                |_, (), _, _| {},
                                            )
                                            .absolute()
                                            .top_0()
                                            .left_0()
                                            .size_full(),
                                        )
                                        .child(create_select_value(session_value))
                                        .child(create_select_indicator(
                                            if select_open {
                                                IconName::ChevronUp
                                            } else {
                                                IconName::ChevronDown
                                            },
                                            14.0,
                                            to_hsla(ui.muted),
                                        ));
                                        if editing || ssh_tabs.is_empty() {
                                            trigger
                                        } else {
                                            trigger.on_click(cx.listener(
                                                move |this, _, window, dcx| {
                                                    this.tunnel_session_select_open =
                                                        !this.tunnel_session_select_open;
                                                    if this.tunnel_session_select_open {
                                                        this.agent_sound_select_open = false;
                                                        this.terminal_colors_select_open = false;
                                                        let highlight = {
                                                            let wb = this.workbench.read(dcx);
                                                            let ids: Vec<String> = wb
                                                                .tabs
                                                                .iter()
                                                                .filter(|tab| {
                                                                    tab.profile.transport
                                                                        == TransportKind::Ssh
                                                                })
                                                                .map(|tab| tab.id.clone())
                                                                .collect();
                                                            let sel = wb
                                                                .tunnels
                                                                .draft
                                                                .session_tab
                                                                .clone()
                                                                .or_else(|| {
                                                                    wb.tabs
                                                                        .get(wb.active_tab_idx)
                                                                        .filter(|tab| {
                                                                            tab.profile.transport
                                                                                == TransportKind::Ssh
                                                                        })
                                                                        .map(|tab| tab.id.clone())
                                                                });
                                                            sel.and_then(|sid| {
                                                                ids.iter()
                                                                    .position(|id| *id == sid)
                                                            })
                                                            .unwrap_or(0)
                                                        };
                                                        this.tunnel_session_highlight = highlight;
                                                        this.show_select_popup(
                                                            DialogSelectPopup::TunnelSession,
                                                            window,
                                                            dcx,
                                                        );
                                                    }
                                                    dcx.notify();
                                                    dcx.stop_propagation();
                                                },
                                            ))
                                        }
                                    }),
                            ),
                    )
                    .child(
                        div().flex().gap(px(10.0))
                            .child(
                                div().flex_1().min_w_0().flex().flex_col().gap(px(6.0))
                                    .child(create_form_label(
                                        tr("Listen on this computer").to_uppercase(),
                                        &ui,
                                    ))
                                    .child(self.session_text_field_with_placeholder(
                                        "tunnel-bind",
                                        ActiveTextInput::TunnelBind,
                                        listen,
                                        "127.0.0.1",
                                        &ui,
                                        cx,
                                    )),
                            )
                            .child(
                                div().w(px(90.0)).flex().flex_col().gap(px(6.0))
                                    .child(create_form_label(tr("Port").to_uppercase(), &ui))
                                    .child(self.session_text_field_with_placeholder(
                                        "tunnel-bind-port",
                                        ActiveTextInput::TunnelBindPort,
                                        listen_port,
                                        "auto",
                                        &ui,
                                        cx,
                                    )),
                            ),
                    )
                .when(kind != Kind::Dynamic, |el| {
                    el.child(div().flex().gap(px(10.0)).child(
                        div().flex_1().min_w_0().flex().flex_col().gap(px(6.0)).child(
                            create_form_label(
                                tr("Destination (as seen from the server)").to_uppercase(),
                                &ui,
                            ),
                        ).child(self.session_text_field_with_placeholder(
                            "tunnel-target",
                            ActiveTextInput::TunnelTarget,
                            dest,
                            "localhost",
                            &ui,
                            cx,
                        )),
                    ).child(
                        div().w(px(90.0)).flex().flex_col().gap(px(6.0)).child(
                            create_form_label(tr("Port").to_uppercase(), &ui),
                        ).child(self.session_text_field_with_placeholder(
                            "tunnel-target-port",
                            ActiveTextInput::TunnelTargetPort,
                            dest_port,
                            "",
                            &ui,
                            cx,
                        )),
                    ))
                })
                .child(
                    create_checkbox("tunnel-auto", auto, tr("Start when MetroTerm starts"), &ui)
                        .on_click(cx.listener(|this, _, _, dcx| {
                            this.workbench.update(dcx, |wb, wcx| {
                                wb.tunnels.draft.auto_start = !wb.tunnels.draft.auto_start;
                                wcx.notify();
                            });
                        })),
                )
                .child(
                    div().w_full()
                        .p(px(10.0))
                        .border_1()
                        .border_color(to_hsla(ui.line))
                        .bg(to_hsla(ui.control_bg))
                        .text_size(metroterm_ui::ui_text_size(11.0))
                        .text_color(to_hsla(ui.muted))
                        .child(
                            div().flex().flex_wrap().gap(px(4.0)).items_center()
                                .child(help_first)
                                .child(
                                    div().px(px(5.0))
                                        .py(px(1.0))
                                        .border_1()
                                        .border_color(to_hsla(ui.line))
                                        .bg(to_hsla(ui.pane_title_bg))
                                        .text_color(to_hsla(ui.ink))
                                        .child(help_chip),
                                )
                                .child(help_last),
                        ),
                )
                .when(!error.is_empty(), |el| {
                    el.child(
                        div().text_size(metroterm_ui::ui_text_size(11.0))
                            .text_color(to_hsla(ui.ink))
                            .child(error),
                    )
                }),
            ))
            .child(
                create_dialog_footer(&ui)
                    .child(
                        create_dialog_secondary_button("tunnel-cancel", &ui)
                            .on_click(cx.listener(|this, _, window, dcx| {
                                this.close_self(window, dcx)
                            }))
                            .child(tr("Cancel")),
                    )
                    .child(
                        create_dialog_primary_button("tunnel-save", &ui)
                            .on_click(cx.listener(|this, _, _, dcx| {
                                this.workbench
                                    .update(dcx, |wb, wcx| wb.save_tunnel_draft(wcx));
                            }))
                            .child(tr("Save"))
                            .child(create_icon(
                                IconName::ArrowRight,
                                14.0,
                                to_hsla(ui.primary_button_ink),
                            )),
                    ),
            )
    }
}
impl Workbench {
    pub(in crate::shell) fn render_tunnel_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.theme.ui;
        let rows: Vec<_> = self
            .tunnels
            .configs
            .iter()
            .map(|config| {
                let run = self.tunnels.runs.get(&config.id);
                let state = match run.map(|r| &r.phase) {
                    Some(Phase::Starting) => tr("Starting"),
                    Some(Phase::Stopping) => tr("Stopping"),
                    Some(Phase::Running(_)) => tr("Running"),
                    None => tr("Stopped"),
                };
                (
                    config.id.clone(),
                    config.name.clone(),
                    state.to_owned(),
                    run.is_some(),
                )
            })
            .collect();
        div()
            .id("tunnel-panel-scroll")
            .flex_1()
            .w_full()
            .overflow_y_scroll()
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                create_dialog_secondary_button("tunnel-manage", &ui)
                    .on_click(
                        cx.listener(|wb, _, _, cx| wb.open_modal_window(ActiveModal::Tunnels, cx)),
                    )
                    .child(tr("Manage tunnels")),
            )
            .when(rows.is_empty(), |el| {
                el.child(create_form_hint(tr("No saved tunnels."), &ui))
            })
            .children(
                rows.into_iter()
                    .enumerate()
                    .map(|(index, (id, name, state, running))| {
                        let edit_id = id.clone();
                        let delete_id = id.clone();
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(metroterm_ui::ui_text_size(11.0))
                                    .text_color(to_hsla(ui.ink))
                                    .child(format!("{name} · {state}")),
                            )
                            .child(
                                create_dialog_secondary_button(("tunnel-panel-toggle", index), &ui)
                                    .on_click(cx.listener(move |wb, _, _, cx| {
                                        if running {
                                            wb.stop_tunnel(&id, cx);
                                        } else {
                                            wb.start_tunnel(&id, cx);
                                        }
                                    }))
                                    .child(tr(if running { "Stop" } else { "Start" })),
                            )
                            .when(!running, |el| {
                                el.child(
                                    create_dialog_secondary_button(
                                        ("tunnel-panel-edit", index),
                                        &ui,
                                    )
                                    .on_click(cx.listener(move |wb, _, _, cx| {
                                        wb.edit_tunnel(&edit_id, cx);
                                        wb.open_modal_window(ActiveModal::Tunnels, cx);
                                    }))
                                    .child(tr("Edit")),
                                )
                                .child(
                                    create_dialog_secondary_button(
                                        ("tunnel-panel-delete", index),
                                        &ui,
                                    )
                                    .on_click(cx.listener(move |wb, _, _, cx| {
                                        wb.delete_tunnel(&delete_id, cx);
                                    }))
                                    .child(tr("Delete")),
                                )
                            })
                    }),
            )
            .when(!self.tunnels.error.is_empty(), |el| {
                el.child(create_form_hint(self.tunnels.error.clone(), &ui))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Config {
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
    fn configuration_validates_bind_targets_and_saved_identity() {
        let c = sample();
        assert!(c.validate().is_ok());
        let mut changed = c.clone();
        changed.profile.name = "renamed".into();
        assert!(same_identity(&c.profile, &changed.profile));
        changed.profile.host = "other.test".into();
        assert!(!same_identity(&c.profile, &changed.profile));
        changed = c.clone();
        changed.bind = "0.0.0.0:3000".into();
        assert!(changed.validate().is_err());
        changed = c.clone();
        changed.target = "host:0".into();
        assert!(changed.validate().is_err());
        changed = c.clone();
        changed.kind = Kind::Remote;
        changed.bind = "127.0.0.1:0".into();
        assert!(changed.validate().is_err());
        changed.bind = "127.0.0.1:3000".into();
        changed.target = "8.8.8.8:53".into();
        assert!(changed.validate().is_ok());
        changed.target = "127.0.0.1:53".into();
        assert!(changed.validate().is_ok());
        assert!(!State::validate_saved(&[c.clone(), c.clone()]));
        let serialized = serde_json::to_vec(&c).unwrap();
        let restored: Config = serde_json::from_slice(&serialized).unwrap();
        assert!(restored.auto_start);
        assert!(same_identity(&c.profile, &restored.profile));
        assert!(restored.validate().is_ok());
    }
}

#[cfg(all(test, target_os = "linux"))]
mod gui_tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpStream,
        sync::{Arc, Mutex, mpsc},
    };
    fn exchange(addr: SocketAddr, socks_target: Option<u16>) -> mpsc::Receiver<Result<(), String>> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = (|| -> Result<(), String> {
                let mut socket = TcpStream::connect_timeout(&addr, Duration::from_secs(3))
                    .map_err(|e| e.to_string())?;
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .map_err(|e| e.to_string())?;
                if let Some(port) = socks_target {
                    socket.write_all(&[5, 1, 0]).map_err(|e| e.to_string())?;
                    let mut method = [0; 2];
                    socket.read_exact(&mut method).map_err(|e| e.to_string())?;
                    if method != [5, 0] {
                        return Err("SOCKS method failed".into());
                    }
                    let port = port.to_be_bytes();
                    socket
                        .write_all(&[5, 1, 0, 1, 127, 0, 0, 1, port[0], port[1]])
                        .map_err(|e| e.to_string())?;
                    let mut reply = [0; 10];
                    socket.read_exact(&mut reply).map_err(|e| e.to_string())?;
                    if reply[1] != 0 {
                        return Err("SOCKS connect failed".into());
                    }
                }
                socket.write_all(b"GUIOK").map_err(|e| e.to_string())?;
                let mut data = [0; 5];
                socket.read_exact(&mut data).map_err(|e| e.to_string())?;
                if &data != b"GUIOK" {
                    return Err("tunnel response differs".into());
                }
                Ok(())
            })();
            let _ = tx.send(result);
        });
        rx
    }
    fn client_done(client: &Option<mpsc::Receiver<Result<(), String>>>) -> Result<bool, String> {
        match client.as_ref().ok_or("missing client")?.try_recv() {
            Ok(result) => {
                result?;
                Ok(true)
            }
            Err(mpsc::TryRecvError::Empty) => Ok(false),
            Err(e) => Err(e.to_string()),
        }
    }
    #[test]
    #[ignore = "requires isolated X11, disposable sshd, agent, and echo server"]
    fn tunnel_gui_saves_stops_reconnects_and_restores_autostart() {
        let port: u16 = std::env::var("METROTERM_TEST_SSH_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let user = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
        let target: u16 = std::env::var("METROTERM_TEST_TUNNEL_TARGET")
            .unwrap()
            .parse()
            .unwrap();
        let stage = std::env::var("METROTERM_TEST_TUNNEL_GUI_STAGE").unwrap();
        let restore = stage == "restore" || stage == "spawn";
        let skip = stage == "skip";
        let result = Arc::new(Mutex::new(None::<Result<(), String>>));
        let output = result.clone();
        crate::desktop_application().run(move |app| {
            crate::actions::register_keybindings(app);
            let handle = app
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(30.0), px(30.0)),
                            size(px(1100.0), px(720.0)),
                        ))),
                        show: true,
                        ..Default::default()
                    },
                    |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
                )
                .unwrap();
            app.spawn(async move |app| {
                let mut phase = if skip {
                    20
                } else if restore {
                    10
                } else {
                    0
                };
                let mut tunnel_id = String::new();
                let mut extra_id = String::new();
                let mut client: Option<mpsc::Receiver<Result<(), String>>> = None;
                let mut stopped_at = None;
                let mut outcome = Err(format!("timed out at phase {phase}"));
                for _ in 0..350 {
                    app.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    let step = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                        if wb.ssh_prompt.is_some() {
                            wb.respond_ssh_prompt(true, window, cx);
                        }
                        match phase {
                            0 => {
                                let mut profile = ConnectionProfile::local_default();
                                profile.id = "tunnel-gui-ssh".into();
                                profile.name = "Tunnel SSH".into();
                                profile.transport = TransportKind::Ssh;
                                profile.host = "127.0.0.1".into();
                                profile.port = port;
                                profile.username = user.clone();
                                wb.explorer.profiles.push(profile.clone());
                                wb.spawn_tab_from_profile(profile, cx);
                                phase = 1;
                            }
                            1 if wb.tabs.last().is_some_and(|tab| {
                                tab.primary_view.read(cx).session.is_alive()
                            }) =>
                            {
                                wb.open_modal_window(ActiveModal::Tunnels, cx);
                                wb.set_theme_mode(MetroThemeMode::Light, cx);
                                phase = 40;
                            }
                            40 if wb.dialog_window.is_some() => {
                                wb.set_theme_mode(MetroThemeMode::Gold, cx);
                                phase = 41;
                            }
                            41 => {
                                wb.set_theme_mode(MetroThemeMode::Dark, cx);
                                phase = 42;
                            }
                            42 => {
                                wb.tunnels.draft.name = "Test tunnel".into();
                                wb.tunnels.draft.bind_host = "0.0.0.0".into();
                                wb.tunnels.draft.bind_port = "0".into();
                                wb.tunnels.draft.target_host = "127.0.0.1".into();
                                wb.tunnels.draft.target_port = target.to_string();
                                wb.tunnels.draft.auto_start = true;
                                wb.save_tunnel_draft(cx);
                                if !wb.tunnels.configs.is_empty() || wb.tunnels.error.is_empty() {
                                    return Err("unsafe bind was accepted".into());
                                }
                                wb.tunnels.draft.bind_host = "127.0.0.1".into();
                                wb.tunnels.draft.bind_port = "0".into();
                                wb.save_tunnel_draft(cx);
                                tunnel_id = wb
                                    .tunnels
                                    .configs
                                    .first()
                                    .ok_or("tunnel not saved")?
                                    .id
                                    .clone();
                                if !wb.tunnels.configs[0].auto_start {
                                    return Err("auto start not saved".into());
                                }
                                phase = 2;
                            }
                            2 | 11 => {
                                if phase == 11 && tunnel_id.is_empty() {
                                    let config = wb
                                        .tunnels
                                        .configs
                                        .first()
                                        .ok_or("saved config was not restored")?;
                                    if !config.auto_start || config.name != "Edited tunnel" {
                                        return Err("persisted config differs".into());
                                    }
                                    tunnel_id = config.id.clone();
                                    wb.open_modal_window(ActiveModal::Tunnels, cx);
                                }
                                if let Some(Run {
                                    phase: Phase::Running(addr),
                                    ..
                                }) = wb.tunnels.runs.get(&tunnel_id)
                                {
                                    let addr = *addr;
                                    client = Some(exchange(addr, None));
                                    phase = if restore { 12 } else { 3 };
                                }
                            }
                            3 | 12 if client_done(&client)? => {
                                let run = wb
                                    .tunnels
                                    .runs
                                    .get(&tunnel_id)
                                    .ok_or("running tunnel lost")?;
                                if run.handle.stats().sent < 5 || run.handle.stats().received < 5 {
                                    return Err("live traffic statistics missing".into());
                                }
                                wb.stop_tunnel(&tunnel_id, cx);
                                stopped_at = Some(Instant::now());
                                phase = if restore { 13 } else { 4 };
                            }
                            4 | 13
                                if !wb.tunnels.runs.contains_key(&tunnel_id)
                                    && stopped_at.is_some_and(|t| {
                                        t.elapsed() > Duration::from_millis(1300)
                                    }) =>
                            {
                                if restore {
                                    return Ok(true);
                                }
                                wb.edit_tunnel(&tunnel_id, cx);
                                wb.tunnels.draft.name = "Edited tunnel".into();
                                wb.save_tunnel_draft(cx);
                                if wb.tunnels.configs[0].name != "Edited tunnel" {
                                    return Err("edit was not saved".into());
                                }
                                phase = 5;
                            }
                            5 if wb
                                .tunnels
                                .runs
                                .get(&tunnel_id)
                                .is_some_and(|run| matches!(run.phase, Phase::Running(_))) =>
                            {
                                wb.stop_tunnel(&tunnel_id, cx);
                                phase = 6;
                            }
                            6 if !wb.tunnels.runs.contains_key(&tunnel_id) => {
                                let session = &wb
                                    .tabs
                                    .last()
                                    .ok_or("SSH tab missing")?
                                    .primary_view
                                    .read(cx)
                                    .session;
                                session.reconnect();
                                phase = 7;
                            }
                            7 if wb
                                .tunnels
                                .runs
                                .get(&tunnel_id)
                                .is_some_and(|run| matches!(run.phase, Phase::Running(_))) =>
                            {
                                wb.tunnels.draft.name = "SOCKS test".into();
                                wb.tunnels.draft.kind = Kind::Dynamic;
                                wb.tunnels.draft.bind_host = "127.0.0.1".into();
                                wb.tunnels.draft.bind_port = "0".into();
                                wb.tunnels.draft.auto_start = false;
                                wb.save_tunnel_draft(cx);
                                extra_id = wb
                                    .tunnels
                                    .configs
                                    .last()
                                    .ok_or("SOCKS not saved")?
                                    .id
                                    .clone();
                                phase = 30;
                            }
                            30 => {
                                if let Some(Run {
                                    phase: Phase::Running(addr),
                                    ..
                                }) = wb.tunnels.runs.get(&extra_id)
                                {
                                    client = Some(exchange(*addr, Some(target)));
                                    phase = 31;
                                }
                            }
                            31 if client_done(&client)? => {
                                wb.stop_tunnel(&extra_id, cx);
                                phase = 32;
                            }
                            32 if !wb.tunnels.runs.contains_key(&extra_id) => {
                                wb.delete_tunnel(&extra_id, cx);
                                let probe = std::net::TcpListener::bind("127.0.0.1:0")
                                    .map_err(|e| e.to_string())?;
                                let remote_port =
                                    probe.local_addr().map_err(|e| e.to_string())?.port();
                                drop(probe);
                                wb.tunnels.draft.name = "Remote test".into();
                                wb.tunnels.draft.kind = Kind::Remote;
                                wb.tunnels.draft.bind_host = "127.0.0.1".into();
                                wb.tunnels.draft.bind_port = remote_port.to_string();
                                wb.tunnels.draft.target_host = "localhost".into();
                                wb.tunnels.draft.target_port = target.to_string();
                                wb.save_tunnel_draft(cx);
                                extra_id = wb
                                    .tunnels
                                    .configs
                                    .last()
                                    .ok_or("remote tunnel not saved")?
                                    .id
                                    .clone();
                                phase = 33;
                            }
                            33 => {
                                if let Some(Run {
                                    phase: Phase::Running(addr),
                                    ..
                                }) = wb.tunnels.runs.get(&extra_id)
                                {
                                    client = Some(exchange(*addr, None));
                                    phase = 34;
                                }
                            }
                            34 if client_done(&client)? => {
                                wb.stop_tunnel(&extra_id, cx);
                                phase = 35;
                            }
                            35 if !wb.tunnels.runs.contains_key(&extra_id) => {
                                wb.delete_tunnel(&extra_id, cx);
                                wb.persist_workspaces();
                                let saved: SavedWorkspaces = serde_json::from_slice(
                                    &std::fs::read(Workbench::persistence_path().unwrap())
                                        .map_err(|e| e.to_string())?,
                                )
                                .map_err(|e| e.to_string())?;
                                if saved.tunnels.len() != 1 || !saved.tunnels[0].auto_start {
                                    return Err("tunnel persistence missing".into());
                                }
                                return Ok(true);
                            }
                            10 => {
                                phase = 11;
                            }
                            20 if wb.tunnels.launch_pending.is_empty() => {
                                if !wb.tunnels.runs.is_empty()
                                    || wb.tabs.iter().any(|tab| tab.profile.id == "tunnel-gui-ssh")
                                    || !wb.tunnels.error.contains("saved SSH profile")
                                {
                                    return Err(
                                        "changed SSH profile was used for auto-start".into()
                                    );
                                }
                                return Ok(true);
                            }
                            _ => {}
                        }
                        Ok(false)
                    });
                    match step {
                        Ok(Ok(true)) => {
                            outcome = Ok(());
                            break;
                        }
                        Ok(Ok(false)) => {
                            outcome = Err(format!("timed out at phase {phase}"));
                        }
                        Ok(Err(e)) => {
                            outcome = Err(e);
                            break;
                        }
                        Err(e) => {
                            outcome = Err(e.to_string());
                            break;
                        }
                    }
                }
                *output.lock().unwrap() = Some(outcome);
                app.update(|app| app.quit());
            })
            .detach();
        });
        result
            .lock()
            .unwrap()
            .take()
            .expect("GUI task did not finish")
            .expect("tunnel GUI test failed");
    }
}

impl Workbench {
    pub(in crate::shell) fn render_tunnels_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_tunnel_panel(cx)
    }
}
