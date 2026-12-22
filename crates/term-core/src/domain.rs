//! Session domain models: transport kinds, connection profiles, and the Explorer tree.
//! Pure data + queries; no runtime threads or I/O.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::serial;

const fn default_true() -> bool {
    true
}
/// Supported session transport protocols (matching `MetroTerm`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransportKind {
    #[default]
    Local,
    Ssh,
    Telnet,
    RawTcp,
    Serial,
}

impl TransportKind {
    /// Whether this transport owns the local filesystem shown by the Filer.
    /// Remote and serial protocols do not imply a usable file backend.
    #[must_use]
    pub const fn permits_local_filer(self) -> bool {
        match self {
            Self::Local => true,
            Self::Ssh | Self::Telnet | Self::RawTcp | Self::Serial => false,
        }
    }

    #[must_use]
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Local => "LOCAL",
            Self::Ssh => "SSH",
            Self::Telnet => "TELNET",
            Self::RawTcp => "TCP",
            Self::Serial => "SERIAL",
        }
    }
}

/// Optional SOCKS5 / HTTP CONNECT proxy settings for remote sessions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ProxySpec {
    #[default]
    None,
    Socks5 {
        host: String,
        port: u16,
    },
    HttpConnect {
        host: String,
        port: u16,
    },
}

/// Initial SSH authentication preference; secrets and key paths are never stored here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SshAuthPreference {
    #[default]
    Auto,
    Agent,
    Password,
    PrivateKey,
    KeyboardInteractive,
}

impl SshAuthPreference {
    /// Every method in menu order.
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::Agent,
        Self::Password,
        Self::PrivateKey,
        Self::KeyboardInteractive,
    ];

    /// Short English label used as a translation key in the UI.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Agent => "SSH agent",
            Self::Password => "Password",
            Self::PrivateKey => "Public key",
            Self::KeyboardInteractive => "Keyboard-interactive",
        }
    }

    /// One-line description of how the method resolves, for form hints.
    #[must_use]
    pub const fn detail(self) -> &'static str {
        match self {
            Self::Auto => "agent → key → password",
            Self::Agent => "SSH agent keys only",
            Self::Password => "asked on connect",
            Self::PrivateKey => "key file",
            Self::KeyboardInteractive => "challenge prompts",
        }
    }
}

/// A single SSH jump endpoint; credentials are requested separately for each host.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SshJump {
    pub host: String,
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub auth: SshAuthPreference,
    /// Optional key path for this hop (not the key or its passphrase).
    #[serde(default)]
    pub identity_file: Option<String>,
    /// Whether a successful password login for this hop may be stored.
    #[serde(default)]
    pub remember_password: bool,
    /// True when this hop was added by selecting an Explorer SSH profile. Such
    /// hops mirror that profile and are not editable here; custom hops are.
    #[serde(default)]
    pub from_profile: bool,
}

/// A password typed in the connection form for one jump hop. It answers that
/// hop's first password attempt and is never serialized or stored.
#[derive(Clone, Debug)]
pub struct SshJumpPassword {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: zeroize::Zeroizing<String>,
}

/// Saved connection profile in the Left Panel Explorer tree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionProfile {
    pub id: String,
    pub name: String,
    pub folder_id: Option<String>,
    pub transport: TransportKind,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub shell: Option<String>,
    /// Terminal type reported as `TERM` to the spawned program. `None` or an
    /// empty value uses `xterm-256color`.
    #[serde(default)]
    pub term: Option<String>,
    pub initial_cwd: Option<PathBuf>,
    pub proxy: ProxySpec,
    /// Proxy login name only; its password is requested per connection and never serialized.
    #[serde(default)]
    pub proxy_username: Option<String>,
    /// Opt-in: store the proxy password in the OS credential store. The secret is
    /// never serialized; only this flag and an opaque id are.
    #[serde(default)]
    pub proxy_remember_password: bool,
    /// Opaque reference to a stored proxy password, bound to the proxy endpoint
    /// and username. `None` when no password is stored.
    #[serde(default)]
    pub proxy_credential_id: Option<String>,
    #[serde(default)]
    pub use_global_proxy: bool,
    /// Runtime-only reference to the selected OS credential, never in session profiles.
    #[serde(skip)]
    pub global_proxy_credential_id: Option<String>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub local_echo: bool,
    /// Whether this SSH profile exposes the SFTP file browser. Defaults to
    /// enabled so profiles saved before this option existed keep working.
    #[serde(default = "default_true")]
    pub sftp_enabled: bool,
    #[serde(default)]
    pub ssh_auth: SshAuthPreference,
    /// Optional key path (not the key itself or its passphrase). Configuration files are private.
    #[serde(default)]
    pub ssh_identity_file: Option<String>,
    /// Whether a successful password login may be stored in the OS credential
    /// store. The password itself is never serialized; only this preference is.
    #[serde(default)]
    pub ssh_remember_password: bool,
    #[serde(default)]
    pub ssh_jumps: Vec<SshJump>,
    #[serde(default)]
    pub serial: serial::SerialSettings,
}

impl ConnectionProfile {
    #[must_use]
    pub fn local_default() -> Self {
        #[cfg(not(windows))]
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "/bin/bash".to_owned());
        #[cfg(windows)]
        let shell = std::env::var("COMSPEC")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "cmd.exe".to_owned());
        let short_name = std::path::Path::new(&shell)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&shell)
            .to_owned();
        #[cfg(not(windows))]
        let username = std::env::var("USER").unwrap_or_else(|_| "user".to_owned());
        #[cfg(windows)]
        let username = std::env::var("USERNAME").unwrap_or_else(|_| "user".to_owned());
        Self {
            id: "conn-local-shell".to_owned(),
            name: short_name,
            folder_id: Some("folder-local".to_owned()),
            transport: TransportKind::Local,
            host: "localhost".to_owned(),
            port: 0,
            username,
            shell: Some(shell),
            term: None,
            initial_cwd: dirs::home_dir(),
            proxy: ProxySpec::None,
            proxy_username: None,
            proxy_remember_password: false,
            proxy_credential_id: None,
            use_global_proxy: false,
            global_proxy_credential_id: None,
            favorite: false,
            local_echo: false,
            sftp_enabled: true,
            ssh_auth: SshAuthPreference::Auto,
            ssh_identity_file: None,
            ssh_remember_password: false,
            ssh_jumps: Vec::new(),
            serial: serial::SerialSettings::default(),
        }
    }

    /// Effective `TERM` value: the configured non-empty value, otherwise the
    /// built-in `xterm-256color` default.
    #[must_use]
    pub fn term_name(&self) -> &str {
        self.term
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("xterm-256color")
    }

    /// Refresh Explorer metadata without changing the identity or connection settings
    /// of an already-open terminal. Reopening the profile uses the new settings.
    pub fn sync_display_metadata_from(&mut self, saved: &Self) {
        if self.id == saved.id {
            self.name.clone_from(&saved.name);
            self.folder_id.clone_from(&saved.folder_id);
            self.favorite = saved.favorite;
        }
    }

    #[must_use]
    pub fn endpoint_summary(&self) -> String {
        match self.transport {
            TransportKind::Local => {
                let sh = self
                    .shell
                    .as_deref()
                    .unwrap_or("bash")
                    .rsplit('/')
                    .next()
                    .unwrap_or("bash");
                sh.to_owned()
            }
            TransportKind::Ssh => {
                let base = if self.username.is_empty() {
                    self.host.clone()
                } else {
                    format!("{}@{}", self.username, self.host)
                };
                if self.port == 22 || self.port == 0 {
                    base
                } else {
                    format!("{base}:{}", self.port)
                }
            }
            TransportKind::Telnet | TransportKind::RawTcp => {
                format!("{}:{}", self.host, self.port)
            }
            TransportKind::Serial => format!("{} @ {}", self.host, self.serial.baud_rate),
        }
    }
}
