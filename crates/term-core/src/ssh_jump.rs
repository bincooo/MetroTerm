//! Validation for SSH jump routes. DNS aliases cannot be resolved safely here:
//! names are compared lexically and literal IP addresses are canonicalized.
use crate::SshJump;
use std::collections::HashSet;
use std::net::IpAddr;

fn endpoint(host: &str, port: u16) -> anyhow::Result<(String, u16)> {
    let host = host.trim();
    if port == 0 || host.is_empty() || host.len() > 255 {
        anyhow::bail!("Invalid SSH jump route endpoint");
    }
    let canonical = if let Ok(ip) = host.parse::<IpAddr>() {
        ip.to_string()
    } else {
        let name = host.trim_end_matches('.');
        if name.is_empty()
            || !name
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'.' | b'-' | b'_'))
        {
            anyhow::bail!("Invalid SSH jump route host");
        }
        name.to_ascii_lowercase()
    };
    Ok((canonical, port))
}

/// Validate an ordered jump route: at most eight hops, no repeated endpoint
/// (compared against the target as well), and a usable username per hop.
pub fn validate(hops: &[SshJump], host: &str, port: u16) -> anyhow::Result<()> {
    if hops.len() > 8 {
        anyhow::bail!("SSH jump route exceeds eight hops");
    }
    let mut seen = HashSet::new();
    seen.insert(endpoint(host, port)?);
    for hop in hops {
        if hop.username.trim().is_empty()
            || hop.username.len() > 255
            || hop.username.chars().any(|ch| {
                ch.is_whitespace() || ch.is_control() || matches!(ch, ':' | '@' | '|' | ',')
            })
        {
            anyhow::bail!("Invalid SSH jump username");
        }
        if !seen.insert(endpoint(&hop.host, hop.port)?) {
            anyhow::bail!("SSH jump route contains a repeated endpoint");
        }
    }
    Ok(())
}

/// Parse a single `user@host:port|auth` jump entry. IPv6 literals must be
/// enclosed in brackets. Passwords are never accepted.
pub fn parse_hop(entry: &str) -> anyhow::Result<SshJump> {
    use crate::SshAuthPreference;
    let (address, auth) = match entry.trim().split_once('|') {
        Some((address, method)) => (
            address,
            match method.trim() {
                "auto" => SshAuthPreference::Auto,
                "agent" => SshAuthPreference::Agent,
                "password" => SshAuthPreference::Password,
                "key" => SshAuthPreference::PrivateKey,
                "keyboard" => SshAuthPreference::KeyboardInteractive,
                _ => anyhow::bail!("Invalid SSH jump authentication method"),
            },
        ),
        None => (entry.trim(), SshAuthPreference::Auto),
    };
    let (username, address) = address
        .split_once('@')
        .ok_or_else(|| anyhow::anyhow!("SSH jump must be user@host:port"))?;
    if username.contains('@') || address.contains('@') {
        anyhow::bail!("Invalid SSH jump username");
    }
    let (host, port) = address
        .rsplit_once(':')
        .ok_or_else(|| anyhow::anyhow!("SSH jump port is required"))?;
    let host = if host.starts_with('[') {
        let host = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .ok_or_else(|| anyhow::anyhow!("Invalid bracketed SSH jump host"))?;
        host.parse::<std::net::Ipv6Addr>()
            .map_err(|_| anyhow::anyhow!("Invalid IPv6 SSH jump host"))?;
        host
    } else {
        if host.contains(':') {
            anyhow::bail!("IPv6 SSH jump host requires brackets");
        }
        host
    };
    Ok(SshJump {
        host: host.trim().into(),
        port: port.parse()?,
        username: username.trim().into(),
        auth,
        identity_file: None,
        remember_password: false,
        from_profile: false,
    })
}

/// Parse comma-separated `user@host:port|auth` jump entries, first hop first.
/// IPv6 literals must be enclosed in brackets. Passwords are never accepted.
pub fn parse(text: &str, target_host: &str, target_port: u16) -> anyhow::Result<Vec<SshJump>> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut hops = Vec::new();
    for entry in text.split(',') {
        hops.push(parse_hop(entry)?);
        if hops.len() > 8 {
            anyhow::bail!("SSH jump route exceeds eight hops");
        }
    }
    validate(&hops, target_host, target_port)?;
    Ok(hops)
}

/// Format a route for editing without adding any secret material.
#[must_use]
pub fn format(hops: &[SshJump]) -> String {
    use crate::SshAuthPreference;
    hops.iter()
        .map(|hop| {
            let host = if hop.host.contains(':') {
                format!("[{}]", hop.host)
            } else {
                hop.host.clone()
            };
            let auth = match hop.auth {
                SshAuthPreference::Auto => "auto",
                SshAuthPreference::Agent => "agent",
                SshAuthPreference::Password => "password",
                SshAuthPreference::PrivateKey => "key",
                SshAuthPreference::KeyboardInteractive => "keyboard",
            };
            format!("{}@{}:{}|{}", hop.username, host, hop.port, auth)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SshAuthPreference;
    fn hop(host: &str, port: u16) -> SshJump {
        SshJump {
            host: host.into(),
            port,
            username: "user".into(),
            auth: SshAuthPreference::Auto,
            identity_file: None,
            remember_password: false,
            from_profile: false,
        }
    }
    #[test]
    fn editable_routes_round_trip_without_secrets() {
        let hops = parse(
            "alice@example.org:22|agent, bob@[::1]:2222|key",
            "final",
            22,
        )
        .unwrap();
        assert_eq!(parse(&format(&hops), "final", 22).unwrap(), hops);
        assert!(parse("alice@::1:22", "final", 22).is_err());
        assert!(parse("alice@host:22|bad", "final", 22).is_err());
        assert!(parse("alice:secret@host:22", "final", 22).is_err());
        assert!(parse("alice@final:22", "final", 22).is_err());
        assert!(parse("alice@host:22,", "final", 22).is_err());
    }
    #[test]
    fn structured_hops_round_trip_with_per_hop_settings() {
        let hops = vec![SshJump {
            host: "jump.example".into(),
            port: 2222,
            username: "alice".into(),
            auth: SshAuthPreference::PrivateKey,
            identity_file: Some("~/.ssh/id_hop".into()),
            remember_password: true,
            from_profile: false,
        }];
        let json = serde_json::to_string(&hops).unwrap();
        let restored: Vec<SshJump> = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, hops);
        // Legacy hops without the new fields deserialize with safe defaults.
        let legacy: Vec<SshJump> =
            serde_json::from_str(r#"[{"host":"h","port":22,"username":"u"}]"#).unwrap();
        assert_eq!(legacy[0].identity_file, None);
        assert!(!legacy[0].remember_password);
        // Hops saved before the profile flag existed are treated as editable.
        assert!(!legacy[0].from_profile);
    }
    #[test]
    fn single_hop_parses_independently_of_the_target() {
        let hop = parse_hop("alice@jump.example:2222|agent").unwrap();
        assert_eq!(hop.host, "jump.example");
        assert_eq!(hop.port, 2222);
        assert_eq!(hop.username, "alice");
        assert_eq!(hop.auth, SshAuthPreference::Agent);
        // An empty target does not matter to a single hop.
        assert_eq!(parse_hop("bob@[::1]:22").unwrap().host, "::1");
        assert!(parse_hop("alice@::1:22").is_err());
        assert!(parse_hop("alice@host:22|bad").is_err());
        assert!(parse_hop("no-at-sign").is_err());
        assert!(parse_hop("alice@host").is_err());
    }
    #[test]
    fn route_limits_and_detects_repeated_target_or_hop() {
        assert!(validate(&[hop("A.example", 22), hop("a.example.", 22)], "final", 22).is_err());
        assert!(validate(&[hop("::1", 22)], "0:0:0:0:0:0:0:1", 22).is_err());
        assert!(
            validate(
                &(0..8)
                    .map(|i| hop(&format!("h{i}"), 22))
                    .collect::<Vec<_>>(),
                "final",
                22
            )
            .is_ok()
        );
        assert!(
            validate(
                &(0..9)
                    .map(|i| hop(&format!("h{i}"), 22))
                    .collect::<Vec<_>>(),
                "final",
                22
            )
            .is_err()
        );
        assert!(validate(&[hop("bad host", 22)], "final", 22).is_err());
        assert!(validate(&[hop("hop", 0)], "final", 22).is_err());
        let mut empty = hop("hop", 22);
        empty.username.clear();
        assert!(validate(&[empty], "final", 22).is_err());
    }
}
