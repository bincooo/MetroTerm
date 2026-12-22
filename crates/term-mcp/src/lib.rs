//! Security policy for the opt-in, loopback-only desktop MCP server.
//! The explicitly enabled desktop integration exposes bounded read-only actions.
use http::{HeaderMap, header};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

pub const DEFAULT_PORT: u16 = 7690;
pub const MAX_BODY_BYTES: usize = 1024 * 1024;
pub const MAX_RESPONSE_BYTES: usize = 256 * 1024;
pub const MAX_DESKTOP_PAYLOAD: usize = 128 * 1024;
pub const CONFIRM_TIMEOUT_SECS: u64 = 30;

/// Settings are disabled and read-only by default. Tokens must never be logged.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct McpConfig {
    pub enabled: bool,
    pub port: u16,
    pub token: String,
    pub allow_write: bool,
}
impl Default for McpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_PORT,
            token: String::new(),
            allow_write: false,
        }
    }
}
impl McpConfig {
    /// Generate a 256-bit token; fail closed if the operating system RNG fails.
    pub fn generate_token() -> Result<String, &'static str> {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|_| "secure random generator unavailable")?;
        let mut token = String::with_capacity(64);
        for byte in bytes {
            use std::fmt::Write;
            write!(token, "{byte:02x}").map_err(|_| "token generation failed")?;
        }
        Ok(token)
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if !self.enabled {
            return Ok(());
        }
        if self.port == 0 {
            return Err("invalid MCP port");
        }
        if self.token.len() < 32
            || self.token.len() > 256
            || !self
                .token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err("invalid MCP token");
        }
        Ok(())
    }
    #[must_use]
    pub fn bind_address(&self) -> SocketAddr {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), self.port)
    }
}

/// HTTP gate. Require exactly one Host and Authorization header and reject every Origin,
/// including `Origin: null`; DNS-rebinding names, remote peers and disabled config fail closed.
#[must_use]
pub fn authorize_request(config: &McpConfig, peer: SocketAddr, headers: &HeaderMap) -> bool {
    if !config.enabled
        || config.validate().is_err()
        || !peer.ip().is_loopback()
        || headers.contains_key(header::ORIGIN)
    {
        return false;
    }
    let one = |key: http::header::HeaderName| {
        let mut values = headers.get_all(key).iter();
        let first = values.next()?;
        if values.next().is_some() {
            return None;
        }
        first.to_str().ok()
    };
    let Some(host) = one(header::HOST) else {
        return false;
    };
    if host.contains('@') {
        return false;
    }
    let Ok(authority) = host.parse::<http::uri::Authority>() else {
        return false;
    };
    if !matches!(authority.host(), "127.0.0.1" | "localhost")
        || authority.port_u16() != Some(config.port)
    {
        return false;
    }
    let Some(auth) = one(header::AUTHORIZATION).and_then(|v| v.strip_prefix("Bearer ")) else {
        return false;
    };
    constant_time_equal(auth.as_bytes(), config.token.as_bytes())
}
fn constant_time_equal(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    use subtle::ConstantTimeEq;
    bool::from(a.ct_eq(b))
}

/// A terminal mutation is never permitted when caller identity is unknown, even on systems
/// where resolving the client process is unsupported. Approval is explicit and per request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessDecision {
    Allow,
    Disabled,
    ReadOnly,
    UnknownCaller,
    UnknownTarget,
    OwnTerminal,
    NotApproved,
}
/// Preliminary check only; callers must additionally bind identities to the actual request,
/// revalidate configuration and every target's connection generation after approval, and apply
/// this to *all* terminals affected by a window or pane operation. This does not attest callers.
#[must_use]
pub fn check_targets(
    config: &McpConfig,
    write: bool,
    caller: Option<&str>,
    targets: &[&str],
    approved: bool,
) -> AccessDecision {
    if !config.enabled || config.validate().is_err() {
        return AccessDecision::Disabled;
    }
    if !write {
        return AccessDecision::Allow;
    }
    if !config.allow_write {
        return AccessDecision::ReadOnly;
    }
    let Some(caller) = caller.filter(|caller| !caller.is_empty()) else {
        return AccessDecision::UnknownCaller;
    };
    if targets.is_empty() || targets.iter().any(|target| target.is_empty()) {
        return AccessDecision::UnknownTarget;
    }
    if targets.contains(&caller) {
        return AccessDecision::OwnTerminal;
    }
    if !approved {
        return AccessDecision::NotApproved;
    }
    AccessDecision::Allow
}

/// Single-target convenience wrapper. It is not a substitute for a caller identity binding or
/// multi-target validation; window/pane operations must call `check_targets` with every target.
#[must_use]
pub fn check_action(
    config: &McpConfig,
    write: bool,
    caller: Option<&str>,
    target: Option<&str>,
    approved: bool,
) -> AccessDecision {
    match target {
        Some(target) => check_targets(config, write, caller, &[target], approved),
        None => check_targets(config, write, caller, &[], approved),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> McpConfig {
        McpConfig {
            enabled: true,
            port: 7690,
            token: "abcdefghijklmnopqrstuvwxyzABCDEF".into(),
            allow_write: false,
        }
    }
    fn peer() -> SocketAddr {
        "127.0.0.1:12000".parse().unwrap()
    }
    fn headers() -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "localhost:7690".parse().unwrap());
        h.insert(
            header::AUTHORIZATION,
            "Bearer abcdefghijklmnopqrstuvwxyzABCDEF".parse().unwrap(),
        );
        h
    }
    #[test]
    fn off_and_read_only_by_default() {
        let c = McpConfig::default();
        assert!(!c.enabled && !c.allow_write);
        assert!(!authorize_request(&c, peer(), &headers()));
    }
    #[test]
    fn random_token_and_loopback_bind() {
        let a = McpConfig::generate_token().unwrap();
        let b = McpConfig::generate_token().unwrap();
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert_eq!(
            config().bind_address().ip(),
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        );
    }
    #[test]
    fn rejects_origin_rebinding_remote_and_duplicates() {
        let c = config();
        let mut h = headers();
        assert!(authorize_request(&c, peer(), &h));
        h.insert(header::ORIGIN, "null".parse().unwrap());
        assert!(!authorize_request(&c, peer(), &h));
        h.remove(header::ORIGIN);
        h.insert(header::HOST, "evil.example:7690".parse().unwrap());
        assert!(!authorize_request(&c, peer(), &h));
        h.insert(header::HOST, "127.0.0.1:7690".parse().unwrap());
        assert!(!authorize_request(
            &c,
            "192.0.2.1:12000".parse().unwrap(),
            &h
        ));
        h.append(header::HOST, "localhost:7690".parse().unwrap());
        assert!(!authorize_request(&c, peer(), &h));
    }
    #[test]
    fn rejects_wrong_port_missing_bad_and_duplicate_credentials() {
        let c = config();
        let mut h = headers();
        h.insert(header::HOST, "localhost:1234".parse().unwrap());
        assert!(!authorize_request(&c, peer(), &h));
        h.insert(header::HOST, "localhost:7690".parse().unwrap());
        h.remove(header::AUTHORIZATION);
        assert!(!authorize_request(&c, peer(), &h));
        h.insert(header::AUTHORIZATION, "Bearer wrong".parse().unwrap());
        assert!(!authorize_request(&c, peer(), &h));
        h = headers();
        h.append(
            header::AUTHORIZATION,
            "Bearer abcdefghijklmnopqrstuvwxyzABCDEF".parse().unwrap(),
        );
        assert!(!authorize_request(&c, peer(), &h));
    }
    #[test]
    fn multi_terminal_actions_protect_each_affected_terminal() {
        let mut c = config();
        c.allow_write = true;
        assert_eq!(
            check_targets(&c, true, Some("self"), &["tab-a", "self", "tab-b"], true),
            AccessDecision::OwnTerminal
        );
        assert_eq!(
            check_targets(&c, true, Some("self"), &["tab-a", ""], true),
            AccessDecision::UnknownTarget
        );
        assert_eq!(
            check_targets(&c, true, Some("self"), &[], true),
            AccessDecision::UnknownTarget
        );
        assert_eq!(
            check_targets(&c, true, None, &["tab-a"], true),
            AccessDecision::UnknownCaller
        );
        assert_eq!(
            check_targets(&c, true, Some("self"), &["tab-a", "tab-b"], false),
            AccessDecision::NotApproved
        );
        assert_eq!(
            check_targets(&c, true, Some("self"), &["tab-a", "tab-b"], true),
            AccessDecision::Allow
        );
    }
    #[test]
    fn mutation_with_unknown_target_is_never_approved() {
        let mut c = config();
        c.allow_write = true;
        assert_eq!(
            check_action(&c, true, Some("caller"), None, true),
            AccessDecision::UnknownTarget
        );
        assert_eq!(
            check_action(&c, true, Some("caller"), Some(""), true),
            AccessDecision::UnknownTarget
        );
    }
    #[test]
    fn mutations_fail_closed_and_require_approval() {
        let mut c = config();
        assert_eq!(
            check_action(&c, false, None, None, false),
            AccessDecision::Allow
        );
        assert_eq!(
            check_action(&c, true, Some("a"), Some("b"), true),
            AccessDecision::ReadOnly
        );
        c.allow_write = true;
        assert_eq!(
            check_action(&c, true, None, Some("b"), true),
            AccessDecision::UnknownCaller
        );
        assert_eq!(
            check_action(&c, true, Some("a"), Some("a"), true),
            AccessDecision::OwnTerminal
        );
        assert_eq!(
            check_action(&c, true, Some("a"), Some("b"), false),
            AccessDecision::NotApproved
        );
        assert_eq!(
            check_action(&c, true, Some("a"), Some("b"), true),
            AccessDecision::Allow
        );
    }
    #[test]
    fn invalid_configuration_never_authorizes() {
        let mut c = config();
        c.token = "short".into();
        assert!(c.validate().is_err());
        assert!(!authorize_request(&c, peer(), &headers()));
        c.port = 0;
        assert!(c.validate().is_err());
    }
}

pub mod approval;
pub mod bridge;
pub mod caller;
pub mod runtime;
pub mod transport;

mod wait;

mod agent_wait;
