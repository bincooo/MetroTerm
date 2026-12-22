//! Tunnel configuration, lifecycle and legacy forwarding-spec models.
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use term_core::{
    ConnectionProfile, SharedSshLease, TransportKind,
    tunnel::{LocalKind, TunnelHandle},
};

pub const MAX_TUNNELS: usize = 64;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Local,
    Remote,
    Dynamic,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub bind: String,
    pub target: String,
    pub auto_start: bool,
    pub profile: ConnectionProfile,
}
#[derive(Default)]
pub struct State {
    pub configs: Vec<Config>,
    pub runs: HashMap<String, Run>,
    pub attempts: HashMap<String, SharedSshLease>,
    pub launch_pending: HashSet<String>,
    pub edit_id: Option<String>,
    pub error: String,
    pub draft: Draft,
}
pub struct Run {
    pub handle: TunnelHandle,
    pub phase: Phase,
    pub error: Option<String>,
}
#[derive(Clone, Debug)]
pub enum Phase {
    Starting,
    Running(#[allow(dead_code)] SocketAddr),
    Stopping,
}
pub fn split_host_port(value: &str) -> (String, String) {
    match value.rsplit_once(':') {
        Some((host, port)) => (host.to_owned(), port.to_owned()),
        None => (value.to_owned(), String::new()),
    }
}

pub fn draft_auto_name(draft: &Draft) -> String {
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

#[derive(Clone, Debug)]
pub struct Draft {
    pub name: String,
    pub bind_host: String,
    pub bind_port: String,
    pub target_host: String,
    pub target_port: String,
    pub session_tab: Option<String>,
    pub kind: Kind,
    pub auto_start: bool,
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
pub enum Parsed {
    Local(SocketAddr, LocalKind),
    Remote(u16, String, u16),
}
pub fn same_identity(a: &ConnectionProfile, b: &ConnectionProfile) -> bool {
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
pub fn target_host(value: &str) -> Result<(String, u16), &'static str> {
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
    pub fn validate(&self) -> Result<Parsed, &'static str> {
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
    pub fn saved(&self) -> Vec<Config> {
        self.configs.clone()
    }
    pub fn validate_saved(configs: &[Config]) -> bool {
        let mut ids = HashSet::new();
        configs.len() <= MAX_TUNNELS
            && configs
                .iter()
                .all(|c| c.validate().is_ok() && ids.insert(&c.id))
    }
    pub fn restore(&mut self, configs: Vec<Config>) {
        self.launch_pending = configs
            .iter()
            .filter(|c| c.auto_start)
            .map(|c| c.id.clone())
            .collect();
        self.configs = configs;
    }
    pub fn next_id(&self) -> String {
        (1..)
            .map(|n| format!("tunnel-{n}"))
            .find(|id| self.configs.iter().all(|c| &c.id != id) && !self.runs.contains_key(id))
            .unwrap_or_else(|| format!("tunnel-{}", self.configs.len() + 1))
    }

    pub fn tunnel_editing(&self) -> bool {
        self.edit_id.is_some()
    }
}

/// Legacy forwarding-spec model retained for compatibility with workspace blueprints.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshTunnelSpec {
    pub id: String,
    pub name: String,
    pub kind: TunnelKind,
    pub bind_addr: String,
    pub target_addr: String,
    pub active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TunnelKind {
    LocalForward,
    RemoteForward,
    DynamicSocks5,
}

/// No tunnel is created until a real forwarding backend exists.
#[must_use]
pub fn default_tunnels() -> Vec<SshTunnelSpec> {
    Vec::new()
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

    #[test]
    fn no_default_tunnels_claim_to_be_running() {
        assert!(default_tunnels().is_empty());
    }
}
