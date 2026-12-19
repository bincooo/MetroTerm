//! Session management, Explorer connection tree, and multi-threaded `alacritty_terminal` + PTY runtime.
//!
//! Architecture:
//! - `TerminalEmulator` is constructed on the caller and moved into each session's dedicated engine thread.
//! - Real Unix/Windows PTY I/O (`portable-pty`) streams into `TerminalEmulator::feed_bytes`,
//!   which publishes immutable `Arc<TerminalSnapshot>` frames to GPUI over `async_channel` + `RwLock`.

mod credential_store;
pub mod known_hosts;
pub mod proxy;
mod pty_io;
pub mod serial;
mod shell_integration;
pub mod ssh;
pub mod ssh_jump;
mod ssh_pool;
pub use ssh_pool::SharedSshLease;
pub mod monitor;
pub mod sftp;
mod ssh_transport;
mod tcp;
mod telnet;
pub mod tunnel;

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use async_channel::{Receiver, Sender};
use metroterm_theme::TerminalScheme;
use metroterm_vt::{
    ScrollCommand, TerminalEmulator, TerminalGridSize, TerminalSnapshot, VtKeyInput, VtMouseInput,
};
use parking_lot::{Mutex, RwLock};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};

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
    pub fn sync_display_metadata_from(&mut self, saved: &Self) {        if self.id == saved.id {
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

/// Folder node inside the Left Panel Explorer tree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionFolder {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub collapsed: bool,
}

/// One visible row in the session folder picker. `None` identifies the root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderPickerRow {
    pub id: Option<String>,
    pub parent: Option<Option<String>>,
    pub name: String,
    pub guides: Vec<bool>,
    pub last: bool,
    pub has_children: bool,
    pub session_count: usize,
}

/// Hierarchical session explorer tree with search filtering and recursive counts.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExplorerTree {
    #[serde(default = "default_collapsed")]
    pub favorites_collapsed: bool,
    pub folders: Vec<SessionFolder>,
    pub profiles: Vec<ConnectionProfile>,
}

const fn default_collapsed() -> bool {
    true
}

const fn default_true() -> bool {
    true
}

/// Check the same explicit path or PATH-resolved program that a new PTY would launch.
/// No commands are executed during initialization; availability can change later.
fn local_shell_available(shell: &str, path: &std::ffi::OsStr) -> bool {
    fn executable(path: &std::path::Path) -> bool {
        if !path.is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let Ok(name) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
                return false;
            };
            // SAFETY: `name` is a live NUL-terminated path for the duration of access().
            unsafe { libc::access(name.as_ptr(), libc::X_OK) == 0 }
        }
        #[cfg(not(unix))]
        {
            true
        }
    }
    let program = std::path::Path::new(shell);
    if program.components().count() > 1 || program.is_absolute() {
        executable(program)
    } else {
        std::env::split_paths(path).any(|dir| executable(&dir.join(program)))
    }
}

/// Build only supported presets. Retain the default identity and executable if usable;
/// if its configured path is missing, use an installed preset executable instead.
fn initial_local_profiles(
    default: &ConnectionProfile,
    presets: &[(&str, &str)],
    available: impl Fn(&str) -> bool,
) -> Vec<ConnectionProfile> {
    let default_name = match default.name.rsplit_once('.') {
        Some((stem, extension)) if extension.eq_ignore_ascii_case("exe") => stem,
        _ => default.name.as_str(),
    };
    presets
        .iter()
        .filter_map(|&(name, executable)| {
            let matches_default = default_name.eq_ignore_ascii_case(name);
            let default_usable =
                matches_default && default.shell.as_deref().is_some_and(&available);
            if !default_usable && !available(executable) {
                return None;
            }
            let mut profile = default.clone();
            profile.name = name.to_owned();
            if !matches_default {
                profile.id = format!("conn-local-{name}");
            }
            if !default_usable {
                profile.shell = Some(executable.to_owned());
            }
            Some(profile)
        })
        .collect()
}

impl Default for ExplorerTree {
    fn default() -> Self {
        #[cfg(not(windows))]
        const PRESETS: &[(&str, &str)] = &[("bash", "bash"), ("dash", "dash"), ("zsh", "zsh")];
        #[cfg(windows)]
        const PRESETS: &[(&str, &str)] = &[("cmd", "cmd.exe"), ("powershell", "powershell.exe")];
        Self {
            favorites_collapsed: true,
            folders: vec![
                SessionFolder {
                    id: "folder-shell".into(),
                    name: "Shell sessions".into(),
                    parent_id: None,
                    collapsed: true,
                },
                SessionFolder {
                    id: "folder-local".into(),
                    name: "Local".into(),
                    parent_id: Some("folder-shell".into()),
                    collapsed: true,
                },
            ],
            profiles: initial_local_profiles(
                &ConnectionProfile::local_default(),
                PRESETS,
                |shell| local_shell_available(shell, &std::env::var_os("PATH").unwrap_or_default()),
            ),
        }
    }
}

impl ExplorerTree {
    /// Allocate a stable, non-colliding identifier without relying on terminal IDs.
    #[must_use]
    pub fn fresh_id(&self, prefix: &str) -> String {
        // IDs must not be reused after deleting a profile that still has a running tab.
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        loop {
            let time = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
            let id = format!("{prefix}-{time:x}-{serial:x}");
            if !self.folders.iter().any(|f| f.id == id) && !self.profiles.iter().any(|p| p.id == id)
            {
                return id;
            }
        }
    }

    /// Validate a folder drop using the same cycle, depth and no-op rules as the move.
    #[must_use]
    pub fn can_move_folder_into(&self, source: &str, destination: &str) -> bool {
        if !self.folders.iter().any(|f| f.id == source)
            || !self.folders.iter().any(|f| f.id == destination)
        {
            return false;
        }
        let descendants = self.descendant_folder_ids(source);
        if descendants.contains(destination) {
            return false;
        }
        let mut depth = 0usize;
        let mut current = Some(destination);
        let mut seen = std::collections::HashSet::new();
        while let Some(id) = current {
            if !seen.insert(id) {
                return false;
            }
            let Some(folder) = self.folders.iter().find(|f| f.id == id) else {
                return false;
            };
            current = folder.parent_id.as_deref();
            if current.is_some() {
                depth += 1;
            }
        }
        let mut height = 0usize;
        for folder in self.folders.iter().filter(|f| descendants.contains(&f.id)) {
            let mut distance = 0usize;
            let mut id = folder.id.as_str();
            while id != source {
                let Some(parent) = self
                    .folders
                    .iter()
                    .find(|f| f.id == id)
                    .and_then(|f| f.parent_id.as_deref())
                else {
                    return false;
                };
                distance += 1;
                if distance > self.folders.len() {
                    return false;
                }
                id = parent;
            }
            height = height.max(distance);
        }
        if depth + 1 + height > 16 {
            return false;
        }
        self.folders
            .iter()
            .find(|f| f.id == source)
            .is_some_and(|folder| folder.parent_id.as_deref() != Some(destination))
    }

    /// Move an existing folder into another folder, rejecting cycles and unrenderable depth.
    pub fn move_folder_into(&mut self, source: &str, destination: &str) -> bool {
        if !self.can_move_folder_into(source, destination) {
            return false;
        }
        let folder = self
            .folders
            .iter_mut()
            .find(|f| f.id == source)
            .expect("source checked");
        folder.parent_id = Some(destination.to_owned());
        if let Some(target) = self.folders.iter_mut().find(|f| f.id == destination) {
            target.collapsed = false;
        }
        true
    }

    /// Validate a profile drop without mutating the tree.
    #[must_use]
    pub fn can_move_profile_into(&self, source: &str, destination: &str) -> bool {
        self.folders.iter().any(|f| f.id == destination)
            && self
                .profiles
                .iter()
                .find(|p| p.id == source)
                .is_some_and(|p| p.folder_id.as_deref() != Some(destination))
    }

    /// Move a profile without changing its ID or the contents of a running terminal.
    pub fn move_profile_into(&mut self, source: &str, destination: &str) -> bool {
        if !self.can_move_profile_into(source, destination) {
            return false;
        }
        let profile = self
            .profiles
            .iter_mut()
            .find(|p| p.id == source)
            .expect("source checked");
        profile.folder_id = Some(destination.to_owned());
        if let Some(target) = self.folders.iter_mut().find(|f| f.id == destination) {
            target.collapsed = false;
        }
        true
    }

    #[must_use]
    pub fn descendant_folder_ids(&self, root: &str) -> HashSet<String> {
        let mut ids = HashSet::new();
        if !self.folders.iter().any(|f| f.id == root) {
            return ids;
        }
        ids.insert(root.to_owned());
        loop {
            let before = ids.len();
            for f in &self.folders {
                if f.parent_id.as_ref().is_some_and(|p| ids.contains(p)) {
                    ids.insert(f.id.clone());
                }
            }
            if ids.len() == before {
                break;
            }
        }
        ids
    }

    pub fn delete_folder_subtree(&mut self, root: &str) -> bool {
        let ids = self.descendant_folder_ids(root);
        if ids.is_empty() {
            return false;
        }
        self.folders.retain(|f| !ids.contains(&f.id));
        self.profiles
            .retain(|p| !p.folder_id.as_ref().is_some_and(|id| ids.contains(id)));
        true
    }

    fn duplicate_name(&self, name: &str, parent: Option<&str>, folder: bool) -> String {
        let candidate = format!("{name} (副本)");
        let occupied = |n: &str| {
            if folder {
                self.folders
                    .iter()
                    .any(|f| f.parent_id.as_deref() == parent && f.name == n)
            } else {
                self.profiles
                    .iter()
                    .any(|p| p.folder_id.as_deref() == parent && p.name == n)
            }
        };
        if !occupied(&candidate) {
            return candidate;
        }
        (2_u64..)
            .map(|n| format!("{name} (副本 {n})"))
            .find(|n| !occupied(n))
            .expect("available duplicate name")
    }

    pub fn duplicate_profile(&mut self, id: &str) -> Option<String> {
        let mut copy = self.profiles.iter().find(|p| p.id == id)?.clone();
        copy.name = self.duplicate_name(&copy.name, copy.folder_id.as_deref(), false);
        copy.id = self.fresh_id("conn-copy");
        let new_id = copy.id.clone();
        self.profiles.push(copy);
        Some(new_id)
    }

    /// Copy an entire subtree with new IDs and preserve all parent relationships.
    pub fn duplicate_folder(&mut self, id: &str) -> Option<String> {
        let root = self.folders.iter().find(|f| f.id == id)?.clone();
        let folders = self.folders.clone();
        let profiles = self.profiles.clone();
        let mut new_root = root.clone();
        new_root.id = self.fresh_id("folder-copy");
        new_root.name = self.duplicate_name(&root.name, root.parent_id.as_deref(), true);
        let result = new_root.id.clone();
        self.folders.push(new_root);
        let mut queue = vec![(root.id, result.clone())];
        let mut seen = HashSet::new();
        while let Some((old_id, new_id)) = queue.pop() {
            if !seen.insert(old_id.clone()) {
                continue;
            }
            for profile in profiles
                .iter()
                .filter(|p| p.folder_id.as_deref() == Some(old_id.as_str()))
            {
                let mut copy = profile.clone();
                copy.id = self.fresh_id("conn-copy");
                copy.folder_id = Some(new_id.clone());
                self.profiles.push(copy);
            }
            for folder in folders.iter().filter(|f| {
                f.parent_id.as_deref() == Some(old_id.as_str()) && !seen.contains(&f.id)
            }) {
                let mut copy = folder.clone();
                copy.id = self.fresh_id("folder-copy");
                copy.parent_id = Some(new_id.clone());
                queue.push((folder.id.clone(), copy.id.clone()));
                self.folders.push(copy);
            }
        }
        Some(result)
    }

    pub fn toggle_folder(&mut self, folder_id: &str) {
        if let Some(folder) = self.folders.iter_mut().find(|f| f.id == folder_id) {
            folder.collapsed = !folder.collapsed;
        }
    }

    pub fn add_profile(&mut self, profile: ConnectionProfile) {
        self.profiles.push(profile);
    }

    /// Computes session counts per folder (matching `MetroTerm` `folderCounts`).
    #[must_use]
    pub fn folder_counts(&self) -> HashMap<String, usize> {
        let mut counts = HashMap::new();
        let by_id: HashMap<&str, &SessionFolder> =
            self.folders.iter().map(|f| (f.id.as_str(), f)).collect();
        for profile in &self.profiles {
            let mut cur = profile
                .folder_id
                .as_deref()
                .and_then(|id| by_id.get(id).copied());
            let mut guard = 0usize;
            while let Some(folder) = cur {
                *counts.entry(folder.id.clone()).or_insert(0) += 1;
                cur = folder
                    .parent_id
                    .as_deref()
                    .and_then(|pid| by_id.get(pid).copied());
                guard += 1;
                if guard > 32 {
                    break;
                }
            }
        }
        counts
    }

    /// Build the picker in sibling order, independent of Explorer expansion state.
    /// Counts include descendant sessions, and malformed cyclic/orphan folders are omitted.
    #[must_use]
    pub fn folder_picker_rows(&self, folded: &HashSet<Option<String>>) -> Vec<FolderPickerRow> {
        fn walk(
            tree: &ExplorerTree,
            parent: Option<&str>,
            guides: &[bool],
            folded: &HashSet<Option<String>>,
            counts: &HashMap<String, usize>,
            seen: &mut HashSet<String>,
            out: &mut Vec<FolderPickerRow>,
        ) {
            let children: Vec<_> = tree
                .folders
                .iter()
                .filter(|f| f.parent_id.as_deref() == parent)
                .collect();
            for (index, folder) in children.iter().enumerate() {
                if !seen.insert(folder.id.clone()) {
                    continue;
                }
                let id = Some(folder.id.clone());
                let last = index + 1 == children.len();
                let has_children = tree
                    .folders
                    .iter()
                    .any(|f| f.parent_id.as_deref() == Some(folder.id.as_str()));
                out.push(FolderPickerRow {
                    id: id.clone(),
                    parent: Some(parent.map(str::to_owned)),
                    name: folder.name.clone(),
                    guides: guides.to_vec(),
                    last,
                    has_children,
                    session_count: counts.get(&folder.id).copied().unwrap_or(0),
                });
                if has_children && !folded.contains(&id) {
                    let mut next = guides.to_vec();
                    next.push(!last);
                    walk(tree, Some(&folder.id), &next, folded, counts, seen, out);
                }
            }
        }
        let mut rows = vec![FolderPickerRow {
            id: None,
            parent: None,
            name: String::new(),
            guides: Vec::new(),
            last: true,
            has_children: self.folders.iter().any(|f| f.parent_id.is_none()),
            session_count: self.profiles.len(),
        }];
        if !folded.contains(&None) {
            walk(
                self,
                None,
                &[],
                folded,
                &self.folder_counts(),
                &mut HashSet::new(),
                &mut rows,
            );
        }
        rows
    }

    #[must_use]
    pub fn folder_chain(&self, folder_id: Option<&str>) -> Vec<String> {
        let by_id: HashMap<&str, &SessionFolder> =
            self.folders.iter().map(|f| (f.id.as_str(), f)).collect();
        let mut chain = Vec::new();
        let mut cur = folder_id.and_then(|id| by_id.get(id).copied());
        let mut guard = 0usize;
        while let Some(folder) = cur {
            chain.push(folder.name.clone());
            cur = folder
                .parent_id
                .as_deref()
                .and_then(|pid| by_id.get(pid).copied());
            guard += 1;
            if guard > 16 {
                break;
            }
        }
        chain.reverse();
        chain
    }

    #[must_use]
    pub fn filter_profiles(&self, query: &str) -> Vec<&ConnectionProfile> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return self.profiles.iter().collect();
        }
        self.profiles
            .iter()
            .filter(|p| {
                p.name.to_lowercase().contains(&q)
                    || p.host.to_lowercase().contains(&q)
                    || p.username.to_lowercase().contains(&q)
                    || p.transport.badge().to_lowercase().contains(&q)
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum SessionRuntimeState {
    #[default]
    Connecting = 0,
    Online = 1,
    Disconnected = 2,
    /// Peer closed its send side; this connection may still accept input.
    ReadClosed = 3,
}

// The authoritative status remains available even when the bounded event queue
// drops a notification. Only the worker transitions it; readers never guess.
struct SessionStatus {
    state: AtomicU8,
    online_epoch: AtomicU64,
}

impl SessionStatus {
    fn new() -> Self {
        Self {
            state: AtomicU8::new(SessionRuntimeState::Connecting as u8),
            online_epoch: AtomicU64::new(u64::MAX),
        }
    }

    fn get(&self) -> SessionRuntimeState {
        match self.state.load(Ordering::Acquire) {
            0 => SessionRuntimeState::Connecting,
            1 => SessionRuntimeState::Online,
            3 => SessionRuntimeState::ReadClosed,
            _ => SessionRuntimeState::Disconnected,
        }
    }

    fn set_online(&self, epoch: u64, events: &Sender<SessionEvent>) {
        self.online_epoch.store(epoch, Ordering::Release);
        self.set(SessionRuntimeState::Online, events);
    }

    fn set(&self, state: SessionRuntimeState, events: &Sender<SessionEvent>) {
        self.state.store(state as u8, Ordering::Release);
        let _ = events.try_send(SessionEvent::StateChanged(state));
    }
}

const COMMAND_QUEUE_LENGTH: usize = 512;
const INPUT_MAX_QUEUED: usize = 256;
const INPUT_MAX_BYTES: usize = 4 * 1024 * 1024;
const INPUT_MAX_ITEM_BYTES: usize = 64 * 1024;

#[derive(Default)]
struct InputBudget {
    items: usize,
    bytes: usize,
}
impl InputBudget {
    fn reserve(&mut self, bytes: usize) -> bool {
        if bytes > INPUT_MAX_ITEM_BYTES
            || self.items >= INPUT_MAX_QUEUED
            || self.bytes.saturating_add(bytes) > INPUT_MAX_BYTES
        {
            return false;
        }
        self.items += 1;
        self.bytes += bytes;
        true
    }
    fn release(&mut self, bytes: usize) {
        self.items = self.items.saturating_sub(1);
        self.bytes = self.bytes.saturating_sub(bytes);
    }
}

#[derive(Debug)]
pub enum SessionCommand {
    WriteRaw(u64, Vec<u8>),
    Key(u64, VtKeyInput),
    Mouse(u64, VtMouseInput),
    Focus(u64, bool),
    Paste(u64, String),
    Resize(TerminalGridSize),
    Scroll(ScrollCommand),
    ApplyScheme(TerminalScheme),
    ClearScreen,
    ClearScrollback,
    CaptureAllSelection {
        reply: Sender<std::result::Result<(Arc<TerminalSnapshot>, String), String>>,
    },
    CaptureLogicalLine {
        expected: Arc<TerminalSnapshot>,
        row: u16,
        reply: Sender<std::result::Result<String, String>>,
    },
    NavigateSearch {
        older: bool,
    },
    CaptureRecent {
        epoch: u64,
        rows: usize,
        reply: Sender<std::result::Result<metroterm_vt::RecentText, String>>,
    },
    ExportRetained {
        ansi: bool,
        reply: Sender<std::result::Result<String, String>>,
    },
    Reconnect(u64),
    Disconnect(u64),
    Shutdown,
}

impl SessionCommand {
    fn input_bytes(&self) -> Option<usize> {
        match self {
            Self::WriteRaw(_, bytes) => Some(bytes.len()),
            Self::Key(_, key) => Some(
                key.key
                    .len()
                    .saturating_add(key.text.as_ref().map_or(0, String::len)),
            ),
            Self::Mouse(_, _) | Self::Focus(_, _) => Some(0),
            Self::Paste(_, text) => Some(text.len()),
            _ => None,
        }
    }

    fn input_epoch(&self) -> Option<u64> {
        match self {
            Self::WriteRaw(epoch, _)
            | Self::Key(epoch, _)
            | Self::Mouse(epoch, _)
            | Self::Focus(epoch, _)
            | Self::Paste(epoch, _) => Some(*epoch),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum SessionEvent {
    FrameUpdated(u64),
    TitleChanged(String),
    CwdChanged(String),
    Bell,
    Error(String),
    ClipboardWrite(String),
    StateChanged(SessionRuntimeState),
    Exited(Option<u32>),
}

/// Answer to an unknown-host-key question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKeyDecision {
    Reject,
    /// Trust the key for this connection only; do not write `known_hosts`.
    AcceptOnce,
    /// Trust the key and persist it for later connections.
    AcceptAndSave,
}

/// Host identity question bound to a specific session lifecycle epoch.
pub struct SessionHostKeyPrompt {
    pub identity: known_hosts::HostIdentity,
    answer: Sender<HostKeyDecision>,
    epoch: u64,
    owner: Arc<AtomicU64>,
}

/// Text supplied by the server is untrusted and displayed as text, not terminal output.
#[derive(Debug)]
pub enum SessionAuthPromptKind {
    Password,
    ProxyPassword {
        proxy_host: String,
        username: String,
    },
    PrivateKeyPath,
    PrivateKeyPassphrase,
    KeyboardInteractive {
        name: String,
        instructions: String,
        question: String,
        echo: bool,
        index: usize,
        total: usize,
    },
}
enum SessionPasswordAnswer {
    Secret {
        value: zeroize::Zeroizing<String>,
        remember: bool,
    },
    UseStored,
    ForgetStored,
    KeyboardInteractive,
    PrivateKey,
    /// Abandon the in-progress private-key prompt and ask for the method again,
    /// so the prompt window can switch back to password authentication.
    UsePassword,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialNotice {
    NotFound,
    Unavailable,
    Deleted,
    Rejected,
    NextFactor {
        password: bool,
        keyboard: bool,
        public_key: bool,
    },
}
/// The SSH endpoint that is requesting authentication, independent of the final target.
#[derive(Clone, Debug)]
pub struct SessionAuthEndpoint {
    pub host: String,
    pub port: u16,
    pub username: String,
}
/// One ephemeral authentication request, bound to its session and generation.
pub struct SessionPasswordPrompt {
    pub endpoint: Option<SessionAuthEndpoint>,
    pub attempt: u8,
    pub notice: Option<CredentialNotice>,
    pub kind: SessionAuthPromptKind,
    /// Pre-check the prompt's "remember password" choice from the saved profile.
    /// The password is only stored if the user confirms at the prompt.
    pub remember_password: bool,
    answer: Sender<SessionPasswordAnswer>,
    epoch: u64,
    owner: Arc<AtomicU64>,
}

impl SessionPasswordPrompt {
    /// Whether this prompt is a private-key question that can be answered by
    /// switching back to password authentication. The worker then asks for the
    /// method again instead of failing the connection.
    #[must_use]
    pub fn accepts_password_switch(&self) -> bool {
        matches!(
            self.kind,
            SessionAuthPromptKind::PrivateKeyPath | SessionAuthPromptKind::PrivateKeyPassphrase
        )
    }
}

/// A snapshot of one live connection generation. Old leases cannot write to a
/// reconnected session; queued writes are checked again by the session worker.
#[derive(Clone)]
pub struct SessionInputLease {
    session: TerminalSessionHandle,
    epoch: u64,
}

impl SessionInputLease {
    #[must_use]
    pub fn is_current(&self) -> bool {
        self.session.is_alive()
            && self.session.input_epoch.load(Ordering::Acquire) == self.epoch
            && self.session.status.online_epoch.load(Ordering::Acquire) == self.epoch
    }
    /// Epoch of this lease, meaningful only while the owning session instance is unchanged.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.epoch
    }
    /// Confirm this lease refers to the exact same session instance, not merely the same epoch.
    #[must_use]
    pub fn belongs_to(&self, session: &TerminalSessionHandle) -> bool {
        Arc::ptr_eq(&self.session.input_epoch, &session.input_epoch)
    }
    /// Capture at most 2,000 newest physical rows and 48 KiB on the session worker.
    /// This is bound to the lease generation; dropping the receiver cancels queued work.
    pub fn capture_recent(
        &self,
        rows: usize,
    ) -> Receiver<std::result::Result<metroterm_vt::RecentText, String>> {
        let (reply, rx) = async_channel::bounded(1);
        if !self.is_current() || !(1..=2_000).contains(&rows) {
            let _ = reply.try_send(Err("Session changed or invalid row count".into()));
        } else if let Err(error) = self.session.cmd_tx.try_send(SessionCommand::CaptureRecent {
            epoch: self.epoch,
            rows,
            reply,
        }) {
            let cmd = error.into_inner();
            if let SessionCommand::CaptureRecent { reply, .. } = cmd {
                let _ = reply.try_send(Err("Session command queue unavailable".into()));
            }
        }
        rx
    }
    /// Returns whether the chunk was accepted by the bounded input queue, not whether the peer consumed it.
    pub fn try_send_raw(&self, bytes: Vec<u8>) -> bool {
        self.is_current()
            && self
                .session
                .send_input(SessionCommand::WriteRaw(self.epoch, bytes))
    }
}

/// Thread-safe handle to a running `alacritty_terminal` terminal session.
#[derive(Clone)]
pub struct TerminalSessionHandle {
    pub session_id: String,
    pub profile: ConnectionProfile,
    cmd_tx: Sender<SessionCommand>,
    event_rx: Receiver<SessionEvent>,
    ssh_prompts: Receiver<SessionHostKeyPrompt>,
    ssh_password_prompts: Receiver<SessionPasswordPrompt>,
    latest_frame: Arc<RwLock<Arc<TerminalSnapshot>>>,
    agent_status: Arc<RwLock<Option<metroterm_agent::AgentStatus>>>,
    agent_viewed: Arc<AtomicBool>,
    agent_alert: Arc<AtomicU64>,
    status: Arc<SessionStatus>,
    #[cfg(any(target_os = "linux", test))]
    child_pid: Arc<AtomicU32>,
    input_budget: Arc<Mutex<InputBudget>>,
    input_error_pending: Arc<AtomicBool>,
    input_epoch: Arc<AtomicU64>,
    lifecycle: Arc<Mutex<Option<SessionCommand>>>,
    control_error_pending: Arc<AtomicBool>,
    pending_search: Arc<Mutex<Option<String>>>,
    shared_term: metroterm_vt::SharedTerm,
}

impl TerminalSessionHandle {
    /// Spawns a live local PTY shell (or remote SSH/preview transport) backed by `TerminalEmulator`.
    /// Bounded default retained-line budget; see `spawn_with_scrollback`.
    pub const DEFAULT_SCROLLBACK_LINES: usize = 20_000;

    pub fn spawn(
        session_id: impl Into<String>,
        profile: ConnectionProfile,
        size: TerminalGridSize,
        scheme: TerminalScheme,
        spawn_real_pty: bool,
    ) -> Result<Self> {
        Self::spawn_with_scrollback(
            session_id,
            profile,
            size,
            scheme,
            spawn_real_pty,
            Self::DEFAULT_SCROLLBACK_LINES,
        )
    }

    /// Spawns a session with an explicit retained-scrollback budget in physical lines
    /// (clamped 1,000..=200,000). Applies to the new session only; existing sessions keep
    /// their current budget.
    pub fn spawn_with_scrollback(
        session_id: impl Into<String>,
        profile: ConnectionProfile,
        size: TerminalGridSize,
        scheme: TerminalScheme,
        spawn_real_pty: bool,
        max_scrollback: usize,
    ) -> Result<Self> {
        Self::spawn_with_initial_password(
            session_id,
            profile,
            size,
            scheme,
            spawn_real_pty,
            max_scrollback,
            None,
        )
    }

    /// Like [`Self::spawn_with_scrollback`], but supplies a password entered in
    /// the connection form for the first SSH password prompt. The secret is moved
    /// into the session worker, answered once, and never stored in the profile.
    pub fn spawn_with_initial_password(
        session_id: impl Into<String>,
        profile: ConnectionProfile,
        size: TerminalGridSize,
        scheme: TerminalScheme,
        spawn_real_pty: bool,
        max_scrollback: usize,
        initial_password: Option<zeroize::Zeroizing<String>>,
    ) -> Result<Self> {
        Self::spawn_with_credentials(
            session_id,
            profile,
            size,
            scheme,
            spawn_real_pty,
            max_scrollback,
            initial_password,
            Vec::new(),
        )
    }

    /// Like `Self::spawn_with_initial_password`, but also supplies passwords
    /// typed in the connection form for individual jump hops. Each is matched to
    /// its hop by endpoint and answers that hop's first password attempt; secrets
    /// live only in the worker and are never written to the profile.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_with_credentials(
        session_id: impl Into<String>,
        profile: ConnectionProfile,
        size: TerminalGridSize,
        scheme: TerminalScheme,
        spawn_real_pty: bool,
        max_scrollback: usize,
        initial_password: Option<zeroize::Zeroizing<String>>,
        jump_passwords: Vec<SshJumpPassword>,
    ) -> Result<Self> {
        let max_scrollback = max_scrollback.clamp(1_000, 200_000);
        let session_id = session_id.into();
        let (cmd_tx, cmd_rx) = async_channel::bounded::<SessionCommand>(COMMAND_QUEUE_LENGTH);
        let (event_tx, event_rx) = async_channel::bounded::<SessionEvent>(256);
        let (ssh_prompt_tx, ssh_prompts) = async_channel::bounded::<SessionHostKeyPrompt>(16);
        let (ssh_password_tx, ssh_password_prompts) =
            async_channel::bounded::<SessionPasswordPrompt>(16);

        // Build an initial snapshot synchronously on a temporary emulator or seed on worker start
        let initial_snapshot = {
            let mut seed = TerminalEmulator::new(size, scheme.clone(), 1_000)
                .context("initialize seed TerminalEmulator")?;
            seed.snapshot(true).context("initial terminal snapshot")?
        };
        let latest_frame = Arc::new(RwLock::new(initial_snapshot));
        // Build the live emulator here so the handle can share its `Term` before
        // the worker thread takes ownership of the emulator.
        let emulator = TerminalEmulator::new(size, scheme, max_scrollback)
            .context("initialize TerminalEmulator")?;
        let shared_term = emulator.term_handle();
        // A real connection is not online until the worker has opened it.
        let status = Arc::new(SessionStatus::new());
        let child_pid = Arc::new(AtomicU32::new(0));
        let input_budget = Arc::new(Mutex::new(InputBudget::default()));
        let input_error_pending = Arc::new(AtomicBool::new(false));
        let input_epoch = Arc::new(AtomicU64::new(0));
        let lifecycle = Arc::new(Mutex::new(None));
        let control_error_pending = Arc::new(AtomicBool::new(false));
        let worker_lifecycle = lifecycle.clone();
        let worker_control_error = control_error_pending.clone();
        let pending_search = Arc::new(Mutex::new(None));
        let worker_search = pending_search.clone();

        let agent_status = Arc::new(RwLock::new(None));
        let agent_viewed = Arc::new(AtomicBool::new(false));
        let agent_alert = Arc::new(AtomicU64::new(0));
        let worker_agent_alert = agent_alert.clone();
        let worker_agent_status = agent_status.clone();
        let worker_agent_viewed = agent_viewed.clone();
        let worker_epoch = input_epoch.clone();
        let worker_budget = input_budget.clone();
        let worker_input_error = input_error_pending.clone();
        let worker_frame = latest_frame.clone();
        let worker_status = status.clone();
        let worker_pid = child_pid.clone();
        let worker_profile = profile.clone();
        let mut initial_password = initial_password;
        let mut jump_passwords = jump_passwords;
        let thread_name = format!("metroterm-vt-{}", session_id);

        thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                let initial_password = initial_password.take();
                let jump_passwords = std::mem::take(&mut jump_passwords);
                run_session_worker(
                    worker_profile,
                    size,
                    emulator,
                    spawn_real_pty,
                    cmd_rx,
                    event_tx,
                    worker_frame,
                    worker_agent_status,
                    worker_agent_viewed,
                    worker_agent_alert,
                    worker_status,
                    worker_pid,
                    worker_budget,
                    worker_input_error,
                    worker_epoch,
                    worker_lifecycle,
                    worker_control_error,
                    worker_search,
                    ssh_prompt_tx,
                    ssh_password_tx,
                    initial_password,
                    jump_passwords,
                );
            })
            .context("spawn alacritty_terminal session worker thread")?;

        Ok(Self {
            session_id,
            profile,
            cmd_tx,
            event_rx,
            ssh_prompts,
            ssh_password_prompts,
            latest_frame,
            agent_status,
            agent_viewed,
            agent_alert,
            status,
            #[cfg(any(target_os = "linux", test))]
            child_pid,
            input_budget,
            input_error_pending,
            input_epoch,
            lifecycle,
            control_error_pending,
            pending_search,
            shared_term,
        })
    }

    #[must_use]
    pub fn snapshot(&self) -> Arc<TerminalSnapshot> {
        self.latest_frame.read().clone()
    }

    /// Clone a handle to the live Alacritty `Term` shared with the session worker.
    ///
    /// The worker owns parsing and PTY I/O; readers may lock the handle briefly
    /// for rendering. Do not hold the lock across a render or block the worker.
    #[must_use]
    pub fn term_handle(&self) -> metroterm_vt::SharedTerm {
        Arc::clone(&self.shared_term)
    }

    /// Only the detected agent metadata, never screen contents.
    #[must_use]
    pub fn agent_status(&self) -> Option<metroterm_agent::AgentStatus> {
        if !self.is_alive()
            || self.input_epoch.load(Ordering::Acquire)
                != self.status.online_epoch.load(Ordering::Acquire)
        {
            return None;
        }
        *self.agent_status.read()
    }

    /// Whether this session is actively viewed by the user.
    pub fn set_agent_viewed(&self, viewed: bool) {
        self.agent_viewed.store(viewed, Ordering::Release);
    }

    /// Consume pending input-needed or prompted completion alerts for this connection generation.
    pub fn take_agent_alert(&self) -> bool {
        if !self.is_alive()
            || self.input_epoch.load(Ordering::Acquire)
                != self.status.online_epoch.load(Ordering::Acquire)
        {
            return false;
        }
        self.agent_alert.swap(0, Ordering::AcqRel) > 0
    }

    /// Compatibility alias for `take_agent_alert`; the pending event can also
    /// represent an agent waiting for input.
    pub fn take_agent_done(&self) -> bool {
        self.take_agent_alert()
    }

    /// Resolves the live working directory of the session (via `/proc/<pid>/cwd` on Linux,
    /// falling back to OSC 7 `cwd` reported by `alacritty_terminal`, then `profile.initial_cwd`).
    ///
    /// A remote path from OSC 7 is only validated as text: `is_dir()` would test the
    /// local filesystem and reject every directory on the other side of an SSH session.
    #[must_use]
    pub fn current_cwd(&self) -> Option<PathBuf> {
        let remote = self.profile.transport != TransportKind::Local;
        #[cfg(target_os = "linux")]
        {
            let pid = self.child_pid.load(Ordering::Relaxed);
            if pid > 0 {
                if let Ok(dir) = std::fs::read_link(format!("/proc/{pid}/cwd")) {
                    if dir.is_dir() {
                        return Some(dir);
                    }
                }
            }
        }
        if let Some(osc_cwd) = self.snapshot().cwd.as_deref() {
            if let Some(candidate) = resolve_reported_cwd(osc_cwd, remote) {
                return Some(candidate);
            }
        }
        self.profile.initial_cwd.clone()
    }

    /// (major, minor) device of the local PTY's controlling terminal, observed through the shell
    /// child process on Linux. Remote/serial/preview sessions and other platforms return None.
    /// This lets the desktop MCP bind a caller's controlling terminal to exactly one local
    /// session; it is an observation, never an authorization capability by itself.
    #[must_use]
    pub fn local_tty_device(&self) -> Option<(u64, u64)> {
        #[cfg(target_os = "linux")]
        {
            let pid = self.child_pid.load(Ordering::Relaxed);
            if pid > 0 {
                if let Ok(text) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                    if let Some(index) = text.rfind(')') {
                        let rest = &text[index + 1..];
                        if let Some(tty_nr) = rest
                            .split_whitespace()
                            .nth(4)
                            .and_then(|field| field.parse::<u64>().ok())
                        {
                            return Some((
                                (tty_nr >> 8) & 0xfff,
                                (tty_nr & 0xff) | ((tty_nr >> 12) & 0xfff00),
                            ));
                        }
                    }
                }
            }
        }
        None
    }

    /// Session events for a **single consumer**.
    ///
    /// `async_channel` load-balances: cloning this `Receiver` splits the stream
    /// rather than broadcasting, so each event reaches exactly one clone. Drive
    /// the stream from one pump and fan out downstream instead of cloning it.
    #[must_use]
    pub fn events(&self) -> &Receiver<SessionEvent> {
        &self.event_rx
    }

    /// Poll connection-bound host-key questions.
    pub fn ssh_host_key_prompts(&self) -> &Receiver<SessionHostKeyPrompt> {
        &self.ssh_prompts
    }

    pub fn ssh_prompt_is_current(&self, prompt: &SessionHostKeyPrompt) -> bool {
        !prompt.answer.is_closed()
            && Arc::ptr_eq(&self.input_epoch, &prompt.owner)
            && self.input_epoch.load(Ordering::Acquire) == prompt.epoch
    }

    /// Serialize approval with disconnect/reconnect/shutdown requests so a stale
    /// question can never approve a later connection generation.
    pub fn answer_ssh_prompt(&self, prompt: SessionHostKeyPrompt, approved: bool) -> bool {
        let _lifecycle = self.lifecycle.lock();
        if !self.ssh_prompt_is_current(&prompt) {
            return false;
        }
        let decision = if approved {
            HostKeyDecision::AcceptAndSave
        } else {
            HostKeyDecision::Reject
        };
        prompt.answer.try_send(decision).is_ok()
    }

    /// Trust this host key for the current connection only. The key is not
    /// written to `known_hosts`, so the next connection asks again.
    pub fn answer_ssh_prompt_once(&self, prompt: SessionHostKeyPrompt) -> bool {
        let _lifecycle = self.lifecycle.lock();
        if !self.ssh_prompt_is_current(&prompt) {
            return false;
        }
        prompt.answer.try_send(HostKeyDecision::AcceptOnce).is_ok()
    }

    pub fn ssh_password_prompts(&self) -> &Receiver<SessionPasswordPrompt> {
        &self.ssh_password_prompts
    }

    pub fn ssh_password_prompt_is_current(&self, prompt: &SessionPasswordPrompt) -> bool {
        !prompt.answer.is_closed()
            && Arc::ptr_eq(&self.input_epoch, &prompt.owner)
            && self.input_epoch.load(Ordering::Acquire) == prompt.epoch
    }

    /// `None` cancels by dropping the response channel. Secrets are never stored
    /// in the profile; stale replies are dropped and zeroized.
    pub fn answer_ssh_password(
        &self,
        prompt: SessionPasswordPrompt,
        secret: Option<zeroize::Zeroizing<String>>,
    ) -> bool {
        let _lifecycle = self.lifecycle.lock();
        if !self.ssh_password_prompt_is_current(&prompt) {
            return false;
        }
        match secret {
            Some(secret) if secret.len() <= 4096 => prompt
                .answer
                .try_send(SessionPasswordAnswer::Secret {
                    value: secret,
                    remember: false,
                })
                .is_ok(),
            _ => false,
        }
    }

    pub fn answer_ssh_password_and_remember(
        &self,
        prompt: SessionPasswordPrompt,
        secret: zeroize::Zeroizing<String>,
    ) -> bool {
        let _lifecycle = self.lifecycle.lock();
        self.ssh_password_prompt_is_current(&prompt)
            && matches!(prompt.kind, SessionAuthPromptKind::Password)
            && secret.len() <= 4096
            && prompt
                .answer
                .try_send(SessionPasswordAnswer::Secret {
                    value: secret,
                    remember: true,
                })
                .is_ok()
    }
    pub fn use_stored_ssh_password(&self, prompt: SessionPasswordPrompt) -> bool {
        let _lifecycle = self.lifecycle.lock();
        self.ssh_password_prompt_is_current(&prompt)
            && matches!(prompt.kind, SessionAuthPromptKind::Password)
            && prompt
                .answer
                .try_send(SessionPasswordAnswer::UseStored)
                .is_ok()
    }
    pub fn forget_stored_ssh_password(&self, prompt: SessionPasswordPrompt) -> bool {
        let _lifecycle = self.lifecycle.lock();
        self.ssh_password_prompt_is_current(&prompt)
            && matches!(prompt.kind, SessionAuthPromptKind::Password)
            && prompt
                .answer
                .try_send(SessionPasswordAnswer::ForgetStored)
                .is_ok()
    }

    /// Select keyboard-interactive only from the initial password-method prompt.
    pub fn choose_ssh_keyboard_interactive(&self, prompt: SessionPasswordPrompt) -> bool {
        let _lifecycle = self.lifecycle.lock();
        self.ssh_password_prompt_is_current(&prompt)
            && matches!(prompt.kind, SessionAuthPromptKind::Password)
            && prompt
                .answer
                .try_send(SessionPasswordAnswer::KeyboardInteractive)
                .is_ok()
    }

    /// Switch an in-progress private-key prompt back to password authentication.
    /// The worker asks for the method again instead of failing the connection.
    pub fn use_ssh_password(&self, prompt: SessionPasswordPrompt) -> bool {
        let _lifecycle = self.lifecycle.lock();
        self.ssh_password_prompt_is_current(&prompt)
            && prompt.accepts_password_switch()
            && prompt
                .answer
                .try_send(SessionPasswordAnswer::UsePassword)
                .is_ok()
    }

    /// Select private-key authentication without saving the key path or passphrase.
    pub fn choose_ssh_private_key(&self, prompt: SessionPasswordPrompt) -> bool {
        let _lifecycle = self.lifecycle.lock();
        self.ssh_password_prompt_is_current(&prompt)
            && matches!(prompt.kind, SessionAuthPromptKind::Password)
            && prompt
                .answer
                .try_send(SessionPasswordAnswer::PrivateKey)
                .is_ok()
    }

    #[must_use]
    pub fn is_alive(&self) -> bool {
        matches!(
            self.runtime_state(),
            SessionRuntimeState::Online | SessionRuntimeState::ReadClosed
        )
    }

    /// Capture a currently online generation for delayed input.
    #[must_use]
    pub fn input_lease(&self) -> Option<SessionInputLease> {
        let lease = SessionInputLease {
            session: self.clone(),
            epoch: self.input_epoch.load(Ordering::Acquire),
        };
        lease.is_current().then_some(lease)
    }

    /// Borrow the authenticated SSH connection for a separate SFTP or direct
    /// TCP consumer. Retain the lease for the lifetime of its channels; close
    /// those channels and release it when `is_current` becomes false.
    #[must_use]
    pub fn shared_ssh(&self) -> Option<SharedSshLease> {
        if !self.is_alive() || self.profile.transport != TransportKind::Ssh {
            return None;
        }
        let trust = dirs::home_dir()?.join(".metroterm").join("ssh");
        let key = ssh_pool::PoolKey::new(&self.profile, &trust);
        ssh_pool::for_owner(&key, &self.input_epoch)
    }

    /// Current state, independent of delivery of the bounded event stream.
    #[must_use]
    pub fn runtime_state(&self) -> SessionRuntimeState {
        self.status.get()
    }

    fn send_input(&self, cmd: SessionCommand) -> bool {
        let bytes = cmd.input_bytes().expect("input command");
        if !self.input_budget.lock().reserve(bytes) {
            self.input_error_pending.store(true, Ordering::Release);
            return false;
        }
        if let Err(err) = self.cmd_tx.try_send(cmd) {
            self.input_budget.lock().release(bytes);
            if matches!(err, async_channel::TrySendError::Full(_)) {
                self.input_error_pending.store(true, Ordering::Release);
            }
            return false;
        }
        true
    }

    fn send_control(&self, cmd: SessionCommand) {
        if matches!(
            self.cmd_tx.try_send(cmd),
            Err(async_channel::TrySendError::Full(_))
        ) {
            self.control_error_pending.store(true, Ordering::Release);
        }
    }

    pub fn send_raw(&self, bytes: impl Into<Vec<u8>>) {
        self.send_input(SessionCommand::WriteRaw(
            self.input_epoch.load(Ordering::Acquire),
            bytes.into(),
        ));
    }
    pub fn send_key(&self, key: VtKeyInput) {
        self.send_input(SessionCommand::Key(
            self.input_epoch.load(Ordering::Acquire),
            key,
        ));
    }
    pub fn send_mouse(&self, mouse: VtMouseInput) {
        self.send_input(SessionCommand::Mouse(
            self.input_epoch.load(Ordering::Acquire),
            mouse,
        ));
    }
    pub fn send_focus(&self, focused: bool) {
        self.send_input(SessionCommand::Focus(
            self.input_epoch.load(Ordering::Acquire),
            focused,
        ));
    }
    pub fn send_paste(&self, text: impl Into<String>) {
        self.send_input(SessionCommand::Paste(
            self.input_epoch.load(Ordering::Acquire),
            text.into(),
        ));
    }

    pub fn resize(&self, size: TerminalGridSize) {
        self.send_control(SessionCommand::Resize(size));
    }

    pub fn scroll(&self, cmd: ScrollCommand) {
        self.send_control(SessionCommand::Scroll(cmd));
    }

    pub fn apply_scheme(&self, scheme: TerminalScheme) {
        self.send_control(SessionCommand::ApplyScheme(scheme));
    }

    pub fn clear_scrollback(&self) {
        self.send_control(SessionCommand::ClearScrollback);
    }

    /// Search requests are processed on the VT owner thread, not the UI thread.
    pub fn set_search(&self, query: String) {
        if query.len() <= 1024 {
            // Coalesce edits and preserve the latest request even if the command queue is full.
            *self.pending_search.lock() = Some(query);
        }
    }

    pub fn navigate_search(&self, older: bool) {
        self.send_control(SessionCommand::NavigateSearch { older });
    }

    /// Capture retained text and its matching viewport in one worker-thread operation.
    pub fn capture_all_selection(
        &self,
    ) -> Receiver<std::result::Result<(Arc<TerminalSnapshot>, String), String>> {
        let (reply, rx) = async_channel::bounded(1);
        if let Err(error) = self
            .cmd_tx
            .try_send(SessionCommand::CaptureAllSelection { reply })
        {
            let (cmd, message) = match error {
                async_channel::TrySendError::Full(cmd) => (cmd, "Session command queue is full"),
                async_channel::TrySendError::Closed(cmd) => (cmd, "Session is closed"),
            };
            if let SessionCommand::CaptureAllSelection { reply } = cmd {
                let _ = reply.try_send(Err(message.to_owned()));
            }
        }
        rx
    }

    /// Capture a logical line only if the originally clicked viewport row is still current.
    pub fn capture_logical_line(
        &self,
        expected: Arc<TerminalSnapshot>,
        row: u16,
    ) -> Receiver<std::result::Result<String, String>> {
        let (reply, rx) = async_channel::bounded(1);
        if let Err(error) = self.cmd_tx.try_send(SessionCommand::CaptureLogicalLine {
            expected,
            row,
            reply,
        }) {
            let (cmd, message) = match error {
                async_channel::TrySendError::Full(cmd) => (cmd, "Session command queue is full"),
                async_channel::TrySendError::Closed(cmd) => (cmd, "Session is closed"),
            };
            if let SessionCommand::CaptureLogicalLine { reply, .. } = cmd {
                let _ = reply.try_send(Err(message.to_owned()));
            }
        }
        rx
    }

    /// Queue a consistent capture on the emulator thread without blocking the UI.
    pub fn export_retained_text(&self) -> Receiver<std::result::Result<String, String>> {
        self.export_retained(false)
    }

    /// Queue a bounded normal-buffer VT-style capture, excluding alternate-screen contents.
    pub fn export_retained_ansi(&self) -> Receiver<std::result::Result<String, String>> {
        self.export_retained(true)
    }

    fn export_retained(&self, ansi: bool) -> Receiver<std::result::Result<String, String>> {
        let (tx, rx) = async_channel::bounded(1);
        if let Err(error) = self
            .cmd_tx
            .try_send(SessionCommand::ExportRetained { ansi, reply: tx })
        {
            let (cmd, reason) = match error {
                async_channel::TrySendError::Full(cmd) => (cmd, "Session command queue is full"),
                async_channel::TrySendError::Closed(cmd) => (cmd, "Session is closed"),
            };
            if let SessionCommand::ExportRetained { reply, .. } = cmd {
                let _ = reply.try_send(Err(reason.to_owned()));
            }
        }
        rx
    }

    fn request_lifecycle(&self, action: LifecycleAction) {
        let mut pending = self.lifecycle.lock();
        if matches!(*pending, Some(SessionCommand::Shutdown)) {
            return;
        }
        let epoch = self
            .input_epoch
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        *pending = Some(match action {
            LifecycleAction::Disconnect => SessionCommand::Disconnect(epoch),
            LifecycleAction::Reconnect => SessionCommand::Reconnect(epoch),
            LifecycleAction::Shutdown => SessionCommand::Shutdown,
        });
    }

    pub fn disconnect(&self) {
        self.request_lifecycle(LifecycleAction::Disconnect);
    }
    pub fn reconnect(&self) {
        self.request_lifecycle(LifecycleAction::Reconnect);
    }
    pub fn shutdown(&self) {
        self.request_lifecycle(LifecycleAction::Shutdown);
    }
}

/// Decide whether a directory reported by the shell (OSC 7) is usable.
///
/// A remote path belongs to the remote host, so it is validated as text only;
/// `is_dir()` would test the local filesystem and reject every remote directory.
fn resolve_reported_cwd(reported: &str, remote: bool) -> Option<PathBuf> {
    let stripped = reported
        .strip_prefix("file://localhost")
        .or_else(|| reported.strip_prefix("file://"))
        .unwrap_or(reported);
    if stripped.is_empty() || stripped.chars().any(char::is_control) {
        return None;
    }
    let candidate = PathBuf::from(stripped);
    if remote || candidate.is_dir() {
        Some(candidate)
    } else {
        None
    }
}

enum LifecycleAction {
    Disconnect,
    Reconnect,
    Shutdown,
}

enum WorkerByteEvent {
    PtyOutput(u64, Vec<u8>),
    PtyEof(u64, Option<u32>),
    PtyError(u64, String),
    TcpConnected(u64),
    TcpReadClosed(u64),
    TcpError(u64, String),
    SshConnected(u64),
    SshError(u64, String),
    SshNotice(u64, &'static str),
    SshEof(u64),
}

fn sanitized_error_text(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(256).collect()
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// Readers can outlive their PTY. Accept data and EOF only from the current
// generation so a delayed old reader cannot modify the new session.
fn current_byte_event(event: WorkerByteEvent, generation: u64) -> Option<WorkerByteEvent> {
    match &event {
        WorkerByteEvent::PtyOutput(id, _)
        | WorkerByteEvent::PtyEof(id, _)
        | WorkerByteEvent::PtyError(id, _)
        | WorkerByteEvent::TcpConnected(id)
        | WorkerByteEvent::TcpReadClosed(id)
        | WorkerByteEvent::TcpError(id, _)
        | WorkerByteEvent::SshConnected(id)
        | WorkerByteEvent::SshError(id, _)
        | WorkerByteEvent::SshNotice(id, _)
        | WorkerByteEvent::SshEof(id)
            if *id == generation =>
        {
            Some(event)
        }
        _ => None,
    }
}

type LivePty = (
    Box<dyn MasterPty + Send>,
    pty_io::PtyWriter,
    Arc<AtomicBool>,
);

fn start_local_reader(
    profile: &ConnectionProfile,
    size: TerminalGridSize,
    generation: u64,
    tx: Sender<WorkerByteEvent>,
    child_pid: &AtomicU32,
) -> Result<LivePty> {
    let (master, writer, mut reader, mut child, integration_dir) = open_local_pty(profile, size)?;
    child_pid.store(child.process_id().unwrap_or(0), Ordering::Relaxed);
    let stop = Arc::new(AtomicBool::new(false));
    let reader_stop = stop.clone();
    let writer = pty_io::PtyWriter::start(writer, stop.clone(), generation, tx.clone());
    thread::spawn(move || {
        // Held for the whole thread: the generated startup files must survive
        // until the shell has read them. Dropped at the end, after the child is
        // reaped, so cleanup never races startup.
        let _integration_dir = integration_dir;
        let stop = reader_stop;
        #[cfg(windows)]
        let _io_cancellation = match pty_io::IoCancellation::start(stop.clone()) {
            Ok(guard) => Some(guard),
            Err(error) => {
                pty_io::emit(
                    &tx,
                    &stop,
                    WorkerByteEvent::PtyError(generation, error.to_string()),
                );
                stop.store(true, Ordering::Release);
                None
            }
        };
        let mut buf = [0u8; 16_384];
        while !stop.load(Ordering::Acquire) {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if !pty_io::emit(
                        &tx,
                        &stop,
                        WorkerByteEvent::PtyOutput(generation, buf[..n].to_vec()),
                    ) {
                        break;
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(4))
                }
                #[cfg(unix)]
                Err(err) if err.raw_os_error() == Some(libc::EIO) => break,
                Err(err) => {
                    pty_io::emit(
                        &tx,
                        &stop,
                        WorkerByteEvent::PtyError(generation, err.to_string()),
                    );
                    break;
                }
            }
        }
        // Only this thread owns and reaps the child. Never signal a PID after
        // another thread has reaped it (and the OS may have reused it).
        let mut killed = false;
        let code = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status.exit_code()),
                Err(_) => break None,
                Ok(None) => {}
            }
            if stop.load(Ordering::Acquire) && !killed {
                let _ = child.kill();
                killed = true;
            }
            thread::sleep(Duration::from_millis(4));
        };
        pty_io::emit(&tx, &stop, WorkerByteEvent::PtyEof(generation, code));
    });
    Ok((master, writer, stop))
}

/// Runtime-owned protocol instance. Dropping a connection cancels only that
/// connection. The PTY reader alone owns and reaps its child process.
enum ConnectionTransport {
    Local {
        master: Option<Box<dyn MasterPty + Send>>,
        writer: pty_io::PtyWriter,
        stop: Arc<AtomicBool>,
    },
    Tcp(tcp::TcpTransport),
    Serial(serial::SerialTransport),
    Ssh(ssh_transport::SshTransport),
}

impl ConnectionTransport {
    fn send(&self, bytes: &[u8]) -> std::result::Result<(), &'static str> {
        match self {
            Self::Local { writer, .. } => writer.send(bytes),
            Self::Tcp(tcp) => tcp.send(bytes),
            Self::Serial(serial) => serial.send(bytes),
            Self::Ssh(ssh) => ssh.send(bytes),
        }
    }
    fn resize(&self, size: TerminalGridSize) -> Result<()> {
        match self {
            Self::Ssh(ssh) => ssh.resize(size),
            Self::Tcp(tcp) => tcp.resize(size),
            Self::Local { master, .. } => {
                master.as_ref().expect("live PTY master").resize(PtySize {
                    rows: size.rows,
                    cols: size.cols,
                    pixel_width: size.cols.saturating_mul(size.cell_width_px),
                    pixel_height: size.rows.saturating_mul(size.cell_height_px),
                })?;
                Ok(())
            }
            Self::Serial(_) => Ok(()),
        }
    }
    fn local_echo(&self, profile: &ConnectionProfile) -> bool {
        matches!(self, Self::Tcp(tcp) if tcp.local_echo(profile.local_echo))
            || (matches!(self, Self::Serial(_)) && profile.local_echo)
    }
}
impl Drop for ConnectionTransport {
    fn drop(&mut self) {
        if let Self::Local { stop, master, .. } = self {
            stop.store(true, Ordering::Release);
            // Closing a pseudoconsole can block while Windows drains pipes. Never
            // make the lifecycle worker wait for that platform cleanup.
            #[cfg(windows)]
            if let Some(master) = master.take() {
                thread::spawn(move || drop(master));
            }
            #[cfg(not(windows))]
            let _ = master;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn open_transport(
    profile: &ConnectionProfile,
    size: TerminalGridSize,
    generation: u64,
    events: Sender<WorkerByteEvent>,
    child_pid: &AtomicU32,
    ssh_prompts: Sender<SessionHostKeyPrompt>,
    ssh_password_prompts: Sender<SessionPasswordPrompt>,
    epoch: u64,
    owner: Arc<AtomicU64>,
    initial_password: Option<zeroize::Zeroizing<String>>,
    jump_passwords: Vec<SshJumpPassword>,
) -> Result<ConnectionTransport> {
    if profile.proxy == ProxySpec::None
        && matches!(
            profile.transport,
            TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp
        )
    {
        if profile.proxy_username.is_some() {
            anyhow::bail!(
                "Proxy authentication requires a configured proxy; no connection was made."
            );
        }
        if profile.use_global_proxy {
            anyhow::bail!("Global proxy is not configured; no connection was made.");
        }
    }
    if profile.transport == TransportKind::Ssh && !profile.ssh_jumps.is_empty() {
        ssh_jump::validate(&profile.ssh_jumps, &profile.host, profile.port)?;
    }
    let proxy_auth = profile
        .proxy_username
        .as_ref()
        .map(|username| proxy::PromptContext {
            username: username.clone(),
            global_credential_id: profile
                .use_global_proxy
                .then(|| profile.global_proxy_credential_id.clone())
                .flatten(),
            session_credential_id: (!profile.use_global_proxy)
                .then(|| profile.proxy_credential_id.clone())
                .flatten(),
            prompts: ssh_password_prompts.clone(),
            epoch,
            owner: owner.clone(),
        });
    match profile.transport {
        TransportKind::Local => {
            let (master, writer, stop) =
                start_local_reader(profile, size, generation, events, child_pid)?;
            Ok(ConnectionTransport::Local {
                master: Some(master),
                writer,
                stop,
            })
        }
        TransportKind::Ssh => Ok(ConnectionTransport::Ssh(
            ssh_transport::SshTransport::start(
                profile,
                size,
                generation,
                events,
                ssh_prompts,
                ssh_password_prompts,
                epoch,
                owner,
                initial_password,
                jump_passwords,
            )?,
        )),
        TransportKind::RawTcp => Ok(ConnectionTransport::Tcp(tcp::TcpTransport::start(
            profile.host.clone(),
            profile.port,
            generation,
            events,
            profile.proxy.clone(),
            proxy_auth,
        ))),
        TransportKind::Telnet => Ok(ConnectionTransport::Tcp(tcp::TcpTransport::start_telnet(
            profile.host.clone(),
            profile.port,
            generation,
            events,
            size,
            profile.term_name().to_owned(),
            profile.proxy.clone(),
            proxy_auth,
        ))),
        TransportKind::Serial if profile.proxy == ProxySpec::None => {
            Ok(ConnectionTransport::Serial(serial::SerialTransport::start(
                profile.host.clone(),
                profile.serial.clone(),
                generation,
                events,
            )))
        }
        TransportKind::Serial => anyhow::bail!("Serial proxy is invalid; no connection was made."),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_session_worker(
    profile: ConnectionProfile,
    initial_size: TerminalGridSize,
    mut emulator: TerminalEmulator,
    spawn_real_pty: bool,
    cmd_rx: Receiver<SessionCommand>,
    event_tx: Sender<SessionEvent>,
    latest_frame: Arc<RwLock<Arc<TerminalSnapshot>>>,
    agent_status: Arc<RwLock<Option<metroterm_agent::AgentStatus>>>,
    agent_viewed: Arc<AtomicBool>,
    agent_alert: Arc<AtomicU64>,
    status: Arc<SessionStatus>,
    child_pid: Arc<AtomicU32>,
    input_budget: Arc<Mutex<InputBudget>>,
    input_error_pending: Arc<AtomicBool>,
    input_epoch: Arc<AtomicU64>,
    lifecycle: Arc<Mutex<Option<SessionCommand>>>,
    control_error_pending: Arc<AtomicBool>,
    pending_search: Arc<Mutex<Option<String>>>,
    ssh_prompts: Sender<SessionHostKeyPrompt>,
    ssh_password_prompts: Sender<SessionPasswordPrompt>,
    initial_password: Option<zeroize::Zeroizing<String>>,
    mut jump_passwords: Vec<SshJumpPassword>,
) {
    let (pty_tx, pty_rx) = async_channel::bounded::<WorkerByteEvent>(512);
    let mut transport: Option<ConnectionTransport> = None;
    let mut generation = 0_u64;
    let mut active_input_epoch = 0_u64;
    let mut grid_size = initial_size;
    let mut agent = metroterm_agent::Detector::new(grid_size.cols, grid_size.rows);
    let mut agent_tick = std::time::Instant::now();
    let mut notifier = metroterm_agent::TurnNotifier::default();
    let mut agent_screen_cleared = false;

    if spawn_real_pty {
        match open_transport(
            &profile,
            grid_size,
            generation,
            pty_tx.clone(),
            &child_pid,
            ssh_prompts.clone(),
            ssh_password_prompts.clone(),
            active_input_epoch,
            input_epoch.clone(),
            initial_password,
            std::mem::take(&mut jump_passwords),
        ) {
            Ok(connection) => {
                let connected = matches!(connection, ConnectionTransport::Local { .. });
                install_agent_probe(&mut agent, &connection, &child_pid);
                transport = Some(connection);
                if connected {
                    status.set_online(active_input_epoch, &event_tx);
                }
            }
            Err(error) => {
                let safe_error = sanitized_error_text(&error.to_string());
                let _ = emulator
                    .feed_bytes(format!("\r\n[Connection failed: {safe_error}]\r\n").as_bytes());
                status.set(SessionRuntimeState::Disconnected, &event_tx);
                publish_snapshot(&mut emulator, true, &latest_frame, &event_tx);
            }
        }
    }

    if !spawn_real_pty {
        // Explicit offline preview only; never used for real desktop remote sessions.
        let banner = format!(
            "\x1b]2;{} ({})\x07\x1b]7;file://localhost{}\x07\x1b[1;38;2;201;210;94m● MetroTerm\x1b[0m · \x1b[38;2;102;217;239malacritty_terminal 0.26.0\x1b[0m · \x1b[1m{}\x1b[0m [{}]\r\nSimulated endpoint (not connected): \x1b[38;2;255;170;92m{}\x1b[0m\r\n\x1b[38;2;134;180;43m{}@{}\x1b[0m:\x1b[38;2;129;154;255m~\x1b[0m$ ",
            profile.name,
            profile.transport.badge(),
            profile
                .initial_cwd
                .as_ref()
                .map_or("/home/user".to_owned(), |p| p.display().to_string()),
            profile.name,
            profile.transport.badge(),
            profile.endpoint_summary(),
            if profile.username.is_empty() {
                "ops"
            } else {
                &profile.username
            },
            profile.host,
        );
        let fx = emulator.feed_bytes(banner.as_bytes());
        forward_side_effects(&fx, None, &mut emulator, &event_tx);
        status.set_online(active_input_epoch, &event_tx);
        publish_snapshot(&mut emulator, true, &latest_frame, &event_tx);
    }

    loop {
        if cmd_rx.is_closed() && cmd_rx.is_empty() {
            transport.take();
            child_pid.store(0, Ordering::Relaxed);
            status.set(SessionRuntimeState::Disconnected, &event_tx);
            return;
        }
        if cmd_rx.is_empty() && pty_rx.is_empty() && lifecycle.lock().is_none() {
            thread::sleep(Duration::from_millis(4));
        }

        let mut dirty = false;
        let mut force_snap = false;
        if let Some(query) = pending_search.lock().take() {
            if let Err(error) = emulator.set_search(&query) {
                let _ = event_tx.try_send(SessionEvent::Error(format!(
                    "Terminal search failed: {error}"
                )));
            }
            dirty = true;
            force_snap = true;
        }
        if input_error_pending.swap(false, Ordering::AcqRel) {
            let _ = emulator.feed_bytes(b"\r\n[Input queue full or input exceeds 64 KiB; nothing was sent for that input.]\r\n");
            dirty = true;
        }
        if control_error_pending.swap(false, Ordering::AcqRel) {
            let message = "Session command queue is full; an operation was rejected.";
            let _ = emulator.feed_bytes(format!("\r\n[{message}]\r\n").as_bytes());
            let _ = event_tx.try_send(SessionEvent::Error(message.to_owned()));
            dirty = true;
        }

        // Drain up to 64 PTY chunks in one batch so heavy output coalesces into 1 render snapshot
        for _ in 0..64 {
            let Ok(byte_ev) = pty_rx.try_recv() else {
                break;
            };
            let Some(byte_ev) = current_byte_event(byte_ev, generation) else {
                continue;
            };
            match byte_ev {
                WorkerByteEvent::PtyOutput(_, bytes) => {
                    agent.feed(&bytes);
                    let fx = emulator.feed_bytes(&bytes);
                    forward_side_effects(&fx, transport.as_ref(), &mut emulator, &event_tx);
                    dirty = true;
                }
                WorkerByteEvent::SshConnected(_) => {
                    status.set_online(active_input_epoch, &event_tx);
                }
                WorkerByteEvent::SshEof(_) => {
                    transport.take();
                    status.set(SessionRuntimeState::Disconnected, &event_tx);
                    let _ = emulator.feed_bytes(b"\r\n[SSH channel closed]\r\n");
                    dirty = true;
                }
                WorkerByteEvent::SshNotice(_, notice) => {
                    let _ = emulator.feed_bytes(format!("\r\n[SSH: {notice}]\r\n").as_bytes());
                    dirty = true;
                }
                WorkerByteEvent::SshError(_, error) => {
                    transport.take();
                    status.set(SessionRuntimeState::Disconnected, &event_tx);
                    let safe_error = sanitized_error_text(&error);
                    let _ = emulator.feed_bytes(
                        format!("\r\n[SSH connection error: {safe_error}]\r\n").as_bytes(),
                    );
                    dirty = true;
                }
                WorkerByteEvent::TcpConnected(_) => {
                    status.set_online(active_input_epoch, &event_tx);
                }
                WorkerByteEvent::TcpReadClosed(_) => {
                    // A peer may half-close its send side while continuing to receive.
                    status.set(SessionRuntimeState::ReadClosed, &event_tx);
                    let _ = emulator.feed_bytes(format!("\r\n[{} peer closed its output; local input remains enabled and writes may fail.]\r\n", profile.transport.badge()).as_bytes());
                    dirty = true;
                }
                WorkerByteEvent::TcpError(_, error) => {
                    transport.take();
                    status.set(SessionRuntimeState::Disconnected, &event_tx);
                    let safe_error = sanitized_error_text(&error);
                    let _ = emulator.feed_bytes(
                        format!(
                            "\r\n[{} connection error: {safe_error}]\r\n",
                            profile.transport.badge()
                        )
                        .as_bytes(),
                    );
                    dirty = true;
                }
                WorkerByteEvent::PtyError(_, error) => {
                    generation = generation.wrapping_add(1);
                    transport.take();
                    child_pid.store(0, Ordering::Relaxed);
                    status.set(SessionRuntimeState::Disconnected, &event_tx);
                    let safe_error = sanitized_error_text(&error);
                    let _ = emulator
                        .feed_bytes(format!("\r\n[PTY I/O error: {safe_error}]\r\n").as_bytes());
                    dirty = true;
                }
                WorkerByteEvent::PtyEof(_, code) => {
                    transport.take();
                    child_pid.store(0, Ordering::Relaxed);
                    status.set(SessionRuntimeState::Disconnected, &event_tx);
                    let _ = event_tx.try_send(SessionEvent::Exited(code));
                }
            }
        }

        // Bound work per frame even if input producers continuously enqueue commands.
        for _ in 0..128 {
            let pending = lifecycle.lock().take();
            let cmd = match pending {
                Some(cmd) => cmd,
                None => match cmd_rx.try_recv() {
                    Ok(cmd) => cmd,
                    Err(_) => break,
                },
            };
            if let Some(bytes) = cmd.input_bytes() {
                input_budget.lock().release(bytes);
            }
            if let Some(epoch) = cmd.input_epoch() {
                // Input captured before a disconnect/reconnect must never reach a later connection.
                if epoch != active_input_epoch || epoch != input_epoch.load(Ordering::Acquire) {
                    continue;
                }
            }
            match cmd {
                SessionCommand::WriteRaw(_, _)
                | SessionCommand::Key(_, _)
                | SessionCommand::Mouse(_, _)
                | SessionCommand::Focus(_, _)
                | SessionCommand::Paste(_, _)
                    if !matches!(
                        status.get(),
                        SessionRuntimeState::Online | SessionRuntimeState::ReadClosed
                    ) => {}
                SessionCommand::WriteRaw(_, bytes) => {
                    notifier.input(&bytes);
                    if !emulator.is_viewport_active() {
                        emulator.scroll(ScrollCommand::Bottom);
                        dirty = true;
                        force_snap = true;
                    }
                    write_or_loopback(
                        &bytes,
                        transport.as_ref(),
                        &mut emulator,
                        &profile,
                        &mut dirty,
                    );
                }
                SessionCommand::Key(_, key_in) => {
                    if key_in.action != metroterm_vt::VtKeyAction::Release
                        && !emulator.is_viewport_active()
                    {
                        emulator.scroll(ScrollCommand::Bottom);
                        dirty = true;
                        force_snap = true;
                    }
                    match emulator.encode_key(&key_in) {
                        Ok(encoded) if !encoded.is_empty() => {
                            if key_in.action != metroterm_vt::VtKeyAction::Release {
                                notifier.input(&encoded);
                            }
                            write_or_loopback(
                                &encoded,
                                transport.as_ref(),
                                &mut emulator,
                                &profile,
                                &mut dirty,
                            );
                        }
                        Ok(_) => {}
                        Err(error) => {
                            let _ = event_tx.try_send(SessionEvent::Error(format!(
                                "Terminal keyboard input failed: {error}"
                            )));
                        }
                    }
                }
                SessionCommand::Mouse(_, mouse_in) => match emulator.encode_mouse(&mouse_in) {
                    Ok(encoded) if !encoded.is_empty() => {
                        write_or_loopback(
                            &encoded,
                            transport.as_ref(),
                            &mut emulator,
                            &profile,
                            &mut dirty,
                        );
                    }
                    Ok(_) => {}
                    Err(error) => {
                        let _ = event_tx.try_send(SessionEvent::Error(format!(
                            "Terminal mouse input failed: {error}"
                        )));
                    }
                },
                SessionCommand::Focus(_, focused) => {
                    let encoded = emulator.encode_focus(focused);
                    if !encoded.is_empty() {
                        write_or_loopback(
                            encoded,
                            transport.as_ref(),
                            &mut emulator,
                            &profile,
                            &mut dirty,
                        );
                    }
                }
                SessionCommand::Paste(_, text) => {
                    if !emulator.is_viewport_active() {
                        emulator.scroll(ScrollCommand::Bottom);
                        dirty = true;
                        force_snap = true;
                    }
                    let bytes = emulator.encode_paste(&text);
                    notifier.input(&bytes);
                    write_or_loopback(
                        &bytes,
                        transport.as_ref(),
                        &mut emulator,
                        &profile,
                        &mut dirty,
                    );
                }
                SessionCommand::Resize(size) => {
                    grid_size = size;
                    agent.resize(size.cols, size.rows);
                    if let Some(connection) = transport.as_ref() {
                        if let Err(error) = connection.resize(size) {
                            let _ = event_tx.try_send(SessionEvent::Error(format!(
                                "Terminal resize failed: {error}"
                            )));
                        }
                    }
                    if let Ok(fx) = emulator.resize(size) {
                        forward_side_effects(&fx, transport.as_ref(), &mut emulator, &event_tx);
                        dirty = true;
                        force_snap = true;
                    }
                }
                SessionCommand::Scroll(scroll) => {
                    emulator.scroll(scroll);
                    dirty = true;
                    force_snap = true;
                }
                SessionCommand::ApplyScheme(new_scheme) => {
                    if emulator.apply_scheme(new_scheme).is_ok() {
                        dirty = true;
                        force_snap = true;
                    }
                }
                SessionCommand::ClearScreen => {
                    if transport.is_some() {
                        write_or_loopback(
                            b"\x0c",
                            transport.as_ref(),
                            &mut emulator,
                            &profile,
                            &mut dirty,
                        );
                    } else {
                        let clear: &[u8] = if spawn_real_pty {
                            b"\x1b[2J\x1b[H"
                        } else {
                            b"\x1b[2J\x1b[H$ "
                        };
                        let _ = emulator.feed_bytes(clear);
                        dirty = true;
                        force_snap = true;
                    }
                }
                SessionCommand::ClearScrollback => match emulator.clear_scrollback() {
                    Ok(()) => {
                        dirty = true;
                        force_snap = true;
                    }
                    Err(error) => {
                        let _ = event_tx.try_send(SessionEvent::Error(format!(
                            "Clear scrollback failed: {error}"
                        )));
                    }
                },
                SessionCommand::NavigateSearch { older } => {
                    if let Err(error) = emulator.navigate_search(older) {
                        let _ = event_tx.try_send(SessionEvent::Error(format!(
                            "Terminal search failed: {error}"
                        )));
                    }
                    dirty = true;
                    force_snap = true;
                }
                SessionCommand::CaptureAllSelection { reply } => {
                    let result = (|| {
                        let text = emulator.retained_text().map_err(|e| e.to_string())?;
                        let snapshot = emulator.snapshot(true).map_err(|e| e.to_string())?;
                        *latest_frame.write() = snapshot.clone();
                        let _ = event_tx.try_send(SessionEvent::FrameUpdated(snapshot.revision));
                        Ok((snapshot, text))
                    })();
                    let _ = reply.try_send(result);
                }
                SessionCommand::CaptureLogicalLine {
                    expected,
                    row,
                    reply,
                } => {
                    let result = (|| {
                        let current = emulator.snapshot(true).map_err(|e| e.to_string())?;
                        if !expected.same_viewport_row(&current, row) {
                            return Err("Terminal row changed".to_owned());
                        }
                        emulator
                            .viewport_logical_line(row)
                            .map_err(|e| e.to_string())
                    })();
                    let _ = reply.try_send(result);
                }
                SessionCommand::CaptureRecent { epoch, rows, reply } => {
                    if reply.is_closed() {
                        continue;
                    }
                    let current = || {
                        epoch == active_input_epoch
                            && epoch == input_epoch.load(Ordering::Acquire)
                            && epoch == status.online_epoch.load(Ordering::Acquire)
                            && matches!(
                                status.get(),
                                SessionRuntimeState::Online | SessionRuntimeState::ReadClosed
                            )
                    };
                    let result = if current() {
                        let value = emulator
                            .recent_text(rows, 48 * 1024)
                            .map_err(|error| error.to_string());
                        if current() {
                            value
                        } else {
                            Err("Session changed".into())
                        }
                    } else {
                        Err("Session changed".into())
                    };
                    let _ = reply.try_send(result);
                }
                SessionCommand::ExportRetained { ansi, reply } => {
                    let result = if ansi {
                        emulator.retained_ansi()
                    } else {
                        emulator.retained_text()
                    }
                    .map_err(|error| error.to_string());
                    let _ = reply.try_send(result);
                }
                SessionCommand::Reconnect(epoch) => {
                    if epoch != input_epoch.load(Ordering::Acquire) {
                        continue;
                    }
                    active_input_epoch = epoch;
                    generation = generation.wrapping_add(1);
                    reset_agent(
                        &mut agent,
                        &agent_status,
                        &agent_alert,
                        &mut notifier,
                        grid_size,
                    );
                    transport.take();
                    child_pid.store(0, Ordering::Relaxed);
                    status.set(SessionRuntimeState::Connecting, &event_tx);
                    emulator.scroll(ScrollCommand::Bottom);
                    let _ =
                        emulator.feed_bytes("\r\n\x1b[2m── reconnecting ──\x1b[0m\r\n".as_bytes());
                    if !spawn_real_pty {
                        let _ = emulator.feed_bytes(b"$ ");
                        status.set_online(active_input_epoch, &event_tx);
                    } else {
                        match open_transport(
                            &profile,
                            grid_size,
                            generation,
                            pty_tx.clone(),
                            &child_pid,
                            ssh_prompts.clone(),
                            ssh_password_prompts.clone(),
                            active_input_epoch,
                            input_epoch.clone(),
                            None,
                            Vec::new(),
                        ) {
                            Ok(connection) => {
                                let connected =
                                    matches!(connection, ConnectionTransport::Local { .. });
                                install_agent_probe(&mut agent, &connection, &child_pid);
                                transport = Some(connection);
                                if connected {
                                    status.set_online(active_input_epoch, &event_tx);
                                }
                            }
                            Err(error) => {
                                let safe_error = sanitized_error_text(&error.to_string());
                                let _ = emulator.feed_bytes(
                                    format!("[Reconnect failed: {safe_error}]\r\n").as_bytes(),
                                );
                                status.set(SessionRuntimeState::Disconnected, &event_tx);
                            }
                        }
                    }
                    dirty = true;
                    force_snap = true;
                }
                SessionCommand::Disconnect(epoch) => {
                    if epoch != input_epoch.load(Ordering::Acquire) {
                        continue;
                    }
                    active_input_epoch = epoch;
                    generation = generation.wrapping_add(1);
                    reset_agent(
                        &mut agent,
                        &agent_status,
                        &agent_alert,
                        &mut notifier,
                        grid_size,
                    );
                    transport.take();
                    child_pid.store(0, Ordering::Relaxed);
                    status.set(SessionRuntimeState::Disconnected, &event_tx);
                }
                SessionCommand::Shutdown => {
                    // Drop queued reply senders so pending captures fail instead of hanging.
                    cmd_rx.close();
                    while cmd_rx.try_recv().is_ok() {}
                    transport.take();
                    child_pid.store(0, Ordering::Relaxed);
                    status.set(SessionRuntimeState::Disconnected, &event_tx);
                    return;
                }
            }
        }

        if agent_tick.elapsed() >= Duration::from_millis(100) {
            agent_tick = std::time::Instant::now();
            if status.get() == SessionRuntimeState::Disconnected {
                if !agent_screen_cleared {
                    agent = metroterm_agent::Detector::new(grid_size.cols, grid_size.rows);
                    notifier = metroterm_agent::TurnNotifier::default();
                    agent_alert.store(0, Ordering::Release);
                    agent_screen_cleared = true;
                }
            } else {
                agent_screen_cleared = false;
            }
            let next = if matches!(
                status.get(),
                SessionRuntimeState::Online | SessionRuntimeState::ReadClosed
            ) {
                agent.tick(agent_viewed.load(Ordering::Acquire))
            } else {
                None
            };
            if notifier.observe(next) {
                agent_alert.fetch_add(1, Ordering::AcqRel);
            }
            *agent_status.write() = next;
        }
        if let Some(effects) = emulator.poll_synchronized_output() {
            forward_side_effects(&effects, transport.as_ref(), &mut emulator, &event_tx);
            dirty = true;
            force_snap = true;
        }
        if emulator.advance_animations() {
            dirty = true;
            force_snap = true;
        }
        // `dirty` also covers viewport scroll, search navigation and style
        // changes. The VT engine already invalidates search when its grid or
        // history changes, so restarting on every repaint loses the selection.
        if emulator.advance_search(false) {
            dirty = true;
            force_snap = true;
        }
        if dirty {
            publish_snapshot(&mut emulator, force_snap, &latest_frame, &event_tx);
        }
    }
}

fn reset_agent(
    agent: &mut metroterm_agent::Detector,
    agent_status: &RwLock<Option<metroterm_agent::AgentStatus>>,
    agent_alert: &AtomicU64,
    notifier: &mut metroterm_agent::TurnNotifier,
    grid_size: TerminalGridSize,
) {
    *agent = metroterm_agent::Detector::new(grid_size.cols, grid_size.rows);
    *agent_status.write() = None;
    agent_alert.store(0, Ordering::Release);
    *notifier = metroterm_agent::TurnNotifier::default();
}

fn install_agent_probe(
    detector: &mut metroterm_agent::Detector,
    connection: &ConnectionTransport,
    child_pid: &AtomicU32,
) {
    #[cfg(unix)]
    if let ConnectionTransport::Local {
        master: Some(master),
        ..
    } = connection
    {
        if let Some(fd) = master.as_raw_fd() {
            if let Some(probe) =
                metroterm_agent::Probe::new(fd, Some(child_pid.load(Ordering::Relaxed)))
            {
                detector.set_probe(probe);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (detector, connection, child_pid);
}

fn write_or_loopback(
    bytes: &[u8],
    transport: Option<&ConnectionTransport>,
    emulator: &mut TerminalEmulator,
    profile: &ConnectionProfile,
    dirty: &mut bool,
) {
    if let Some(connection) = transport {
        match connection.send(bytes) {
            Ok(()) if connection.local_echo(profile) => {
                let _ = emulator.feed_bytes(bytes);
                *dirty = true;
            }
            Ok(()) => {}
            Err(error) => {
                let _ = emulator.feed_bytes(format!("\r\n[{error}]\r\n").as_bytes());
                *dirty = true;
            }
        }
    } else {
        // Interactive local echo for disconnected/simulated remote tabs so Sender & typing are testable offline
        for &b in bytes {
            match b {
                b'\r' | b'\n' => {
                    let prompt = format!(
                        "\r\n\x1b[38;2;134;180;43m{}@{}\x1b[0m:\x1b[38;2;129;154;255m~\x1b[0m$ ",
                        if profile.username.is_empty() {
                            "ops"
                        } else {
                            &profile.username
                        },
                        profile.host
                    );
                    let _ = emulator.feed_bytes(prompt.as_bytes());
                }
                0x7f | 0x08 => {
                    let _ = emulator.feed_bytes(b"\x08 \x08");
                }
                0x03 => {
                    let _ = emulator.feed_bytes(b"^C\r\n$ ");
                }
                _ => {
                    let _ = emulator.feed_bytes(&[b]);
                }
            }
        }
        *dirty = true;
    }
}

fn forward_side_effects(
    fx: &metroterm_vt::VtSideEffects,
    transport: Option<&ConnectionTransport>,
    emulator: &mut TerminalEmulator,
    event_tx: &Sender<SessionEvent>,
) {
    if !fx.pty_replies.is_empty() {
        if let Some(connection) = transport {
            if let Err(error) = connection.send(&fx.pty_replies) {
                let _ = emulator.feed_bytes(format!("\r\n[{error}]\r\n").as_bytes());
                let _ = event_tx.try_send(SessionEvent::Error(error.to_owned()));
            }
        }
    }
    if let Some(title) = &fx.title_changed {
        let _ = event_tx.try_send(SessionEvent::TitleChanged(title.clone()));
    }
    if let Some(cwd) = &fx.cwd_changed {
        let _ = event_tx.try_send(SessionEvent::CwdChanged(cwd.clone()));
    }
    if fx.bells > 0 {
        let _ = event_tx.try_send(SessionEvent::Bell);
    }
    for clip in &fx.clipboard_writes {
        let _ = event_tx.try_send(SessionEvent::ClipboardWrite(clip.clone()));
    }
}

fn publish_snapshot(
    emulator: &mut TerminalEmulator,
    force: bool,
    latest_frame: &Arc<RwLock<Arc<TerminalSnapshot>>>,
    event_tx: &Sender<SessionEvent>,
) {
    if let Ok(snap) = emulator.snapshot(force) {
        let rev = snap.revision;
        *latest_frame.write() = snap;
        let _ = event_tx.try_send(SessionEvent::FrameUpdated(rev));
    }
}

type OpenedPty = (
    Box<dyn MasterPty + Send>,
    Box<dyn Write + Send>,
    Box<dyn Read + Send>,
    Box<dyn portable_pty::Child + Send + Sync>,
    shell_integration::InjectionDir,
);

/// Terminal types that implement the Kitty graphics protocol. Claude Code needs
/// an explicit opt-in before it draws images there, so callers export its force
/// variable when one of these is selected.
fn term_is_kitty_like(term: &str) -> bool {
    let term = term.trim();
    term.eq_ignore_ascii_case("xterm-kitty") || term.eq_ignore_ascii_case("xterm-ghostty")
}

fn open_local_pty(profile: &ConnectionProfile, size: TerminalGridSize) -> Result<OpenedPty> {    let pty_system = native_pty_system();
    let pair = pty_system.openpty(PtySize {
        rows: size.rows,
        cols: size.cols,
        pixel_width: size.cols.saturating_mul(size.cell_width_px),
        pixel_height: size.rows.saturating_mul(size.cell_height_px),
    })?;

    #[cfg(not(windows))]
    let shell = profile
        .shell
        .clone()
        .or_else(|| std::env::var("SHELL").ok().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| "/bin/sh".to_owned());
    #[cfg(windows)]
    let shell = profile
        .shell
        .clone()
        .or_else(|| {
            std::env::var("COMSPEC")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| "cmd.exe".to_owned());
    let mut cmd = CommandBuilder::new(&shell);
    // Applied before the cwd and environment below: an argv-replacing
    // injection rebuilds the builder, which would otherwise discard them.
    let injection = shell_integration::setup(profile.shell.as_deref(), &[], false);
    // Owns the generated startup files. Dropped on any early return below, and
    // handed to the reader thread on success so it outlives shell startup and
    // is removed only after the child is reaped.
    let integration_dir =
        shell_integration::InjectionDir::new(injection.as_ref().and_then(|i| i.dir.clone()));
    if let Some(injection) = &injection {
        shell_integration::apply_shell_integration(&mut cmd, &shell, injection);
    }
    if let Some(cwd) = &profile.initial_cwd {
        if cwd.exists() {
            cmd.cwd(cwd);
        }
    }
    cmd.env("TERM", profile.term_name());
    cmd.env("COLORTERM", "truecolor");
    cmd.env("TERM_PROGRAM", "MetroTerm");
    cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
    // Claude Code 2.x only takes its experimental Kitty image path when this
    // opt-in variable is set, even when `TERM` advertises a Kitty/Ghostty
    // terminal. Export it for those types so images (e.g. the cc-skin-pro
    // portrait) render; the variable is ignored by other programs.
    if term_is_kitty_like(profile.term_name()) {
        cmd.env("CLAUDE_CODE_FORCE_TERMINAL_IMAGES", "1");
    }

    pty_io::make_nonblocking(pair.master.as_ref())?;
    let reader = pair.master.try_clone_reader()?;
    #[cfg(unix)]
    let writer: Box<dyn Write + Send> = {
        use std::os::fd::FromRawFd;
        let fd = pair
            .master
            .as_raw_fd()
            .ok_or_else(|| std::io::Error::other("PTY master has no file descriptor"))?;
        // SAFETY: fd is a valid borrowed master descriptor; fcntl creates an
        // owned duplicate atomically marked close-on-exec for the child shell.
        let duplicated = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
        if duplicated < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: `duplicated` is newly owned and transferred exactly once to File.
        Box::new(unsafe { std::fs::File::from_raw_fd(duplicated) })
    };
    #[cfg(not(unix))]
    let writer = pair.master.take_writer()?;
    let child = pair.slave.spawn_command(cmd)?;
    drop(pair.slave);
    Ok((pair.master, writer, reader, child, integration_dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Poll `condition` for up to eight seconds; returns whether it became true.
    fn wait_until(condition: impl Fn() -> bool) -> bool {
        let until = std::time::Instant::now() + Duration::from_secs(8);
        while std::time::Instant::now() < until {
            if condition() {
                return true;
            }
            thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// Read one HTTP request head (through the blank line) byte by byte.
    fn read_http_request_head(socket: &mut std::net::TcpStream) -> Vec<u8> {
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            socket.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        request
    }

    #[test]
    fn profile_term_defaults_and_round_trips() {
        let profile = ConnectionProfile::local_default();
        assert_eq!(profile.term_name(), "xterm-256color");
        let mut custom = profile.clone();
        custom.term = Some("  xterm-kitty  ".into());
        assert_eq!(custom.term_name(), "xterm-kitty");
        custom.term = Some(String::new());
        assert_eq!(custom.term_name(), "xterm-256color");

        // Profiles saved before TERM existed still deserialize (term -> None).
        let mut json = serde_json::to_value(&profile).unwrap();
        json.as_object_mut().unwrap().remove("term");
        let old: ConnectionProfile = serde_json::from_value(json).unwrap();
        assert_eq!(old.term, None);
        assert_eq!(old.term_name(), "xterm-256color");
    }

    #[test]
    fn kitty_terminal_types_force_terminal_images() {
        assert!(term_is_kitty_like("xterm-kitty"));
        assert!(term_is_kitty_like("xterm-ghostty"));
        assert!(!term_is_kitty_like("xterm-256color"));
        assert!(!term_is_kitty_like("screen-256color"));
    }

    #[test]
    fn initial_explorer_has_only_platform_local_presets() {
        let tree = ExplorerTree::default();
        assert_eq!(tree.folders.len(), 2);
        assert_eq!(tree.folders[0].name, "Shell sessions");
        assert_eq!(tree.folders[0].parent_id, None);
        assert_eq!(tree.folders[1].name, "Local");
        assert_eq!(tree.folders[1].parent_id.as_deref(), Some("folder-shell"));
        assert!(tree.folders.iter().all(|f| f.collapsed));
        #[cfg(not(windows))]
        let allowed = ["bash", "dash", "zsh"].as_slice();
        #[cfg(windows)]
        let allowed = ["cmd", "powershell"].as_slice();
        let path = std::env::var_os("PATH").unwrap_or_default();
        assert!(tree.profiles.iter().all(|p| {
            allowed.contains(&p.name.as_str())
                && p.shell
                    .as_deref()
                    .is_some_and(|shell| local_shell_available(shell, &path))
        }));
        assert!(
            tree.profiles
                .iter()
                .all(|p| p.transport == TransportKind::Local
                    && p.folder_id.as_deref() == Some("folder-local")
                    && !p.favorite)
        );
        assert_eq!(
            tree.profiles
                .iter()
                .map(|p| &p.id)
                .collect::<HashSet<_>>()
                .len(),
            tree.profiles.len()
        );
        assert!(tree.filter_profiles("SSH").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn installed_unix_presets_start_real_pty_and_run_commands() {
        for profile in ExplorerTree::default().profiles {
            let shell = profile.shell.as_deref().unwrap();
            assert!(
                local_shell_available(shell, &std::env::var_os("PATH").unwrap_or_default()),
                "{} unexpectedly unavailable",
                profile.name
            );
            let session = TerminalSessionHandle::spawn(
                format!("test-{}", profile.name),
                profile.clone(),
                TerminalGridSize::default(),
                TerminalScheme::dark(),
                true,
            )
            .unwrap();
            let until = std::time::Instant::now() + Duration::from_secs(8);
            while !session.is_alive() {
                assert!(
                    std::time::Instant::now() < until,
                    "{} did not start",
                    profile.name
                );
                thread::sleep(Duration::from_millis(10));
            }
            // Debian's first interactive zsh can present a setup wizard; quit it
            // without creating user files before exercising the actual prompt.
            if profile.name == "zsh" {
                thread::sleep(Duration::from_millis(600));
                if session
                    .snapshot()
                    .rows
                    .iter()
                    .any(|r| r.text.contains("configuration function for new users"))
                {
                    session.send_raw(b"q".to_vec());
                    thread::sleep(Duration::from_millis(200));
                }
            }
            session.send_raw(b"printf 'PRESET_%s\\n' SHELL_TEST\n".to_vec());
            loop {
                if session
                    .snapshot()
                    .rows
                    .iter()
                    .any(|r| r.text.contains("PRESET_SHELL_TEST"))
                {
                    break;
                }
                assert!(
                    std::time::Instant::now() < until,
                    "{} did not execute command: {:?}",
                    profile.name,
                    session
                        .snapshot()
                        .rows
                        .iter()
                        .map(|r| &r.text)
                        .collect::<Vec<_>>()
                );
                thread::sleep(Duration::from_millis(10));
            }
            session.shutdown();
        }
    }

    #[cfg(unix)]
    #[test]
    fn term_handle_is_readable_from_another_thread() {
        let session = TerminalSessionHandle::spawn(
            "test-term-handle",
            ConnectionProfile::local_default(),
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(8);
        while !session.is_alive() {
            assert!(
                std::time::Instant::now() < until,
                "local shell session did not start"
            );
            thread::sleep(Duration::from_millis(10));
        }
        // The shared handle is `Send + Sync`: another thread can lock the live
        // `Term` while the session worker keeps feeding it.
        let handle = session.term_handle();
        let display_offset = thread::spawn(move || handle.lock().grid().display_offset())
            .join()
            .expect("reader thread must not panic");
        // A live viewport sits at the bottom unless the user has scrolled.
        assert_eq!(display_offset, 0);
        // The existing snapshot path still works alongside the shared handle.
        let snapshot = session.snapshot();
        assert!(!snapshot.rows.is_empty());
        session.shutdown();
    }

    #[test]
    fn event_receiver_clones_split_the_stream() {
        // `async_channel` is a work queue, not a broadcast bus: every message is
        // delivered to exactly one clone. `events()` therefore has a single
        // consumer; Phase 2 must pump once and fan out downstream.
        let (tx, rx) = async_channel::bounded::<SessionEvent>(8);
        let clone = rx.clone();
        tx.try_send(SessionEvent::FrameUpdated(7)).unwrap();
        let received = u8::from(clone.try_recv().is_ok()) + u8::from(rx.try_recv().is_ok());
        assert_eq!(received, 1, "one event must reach exactly one clone");
        assert!(clone.try_recv().is_err() && rx.try_recv().is_err());
    }

    #[test]
    fn presets_exclude_unavailable_and_fall_back_from_invalid_default_path() {
        let mut default = ConnectionProfile::local_default();
        default.name = "bash".into();
        default.shell = Some("/missing/bash".into());
        let presets = [("bash", "bash"), ("dash", "dash"), ("zsh", "zsh")];
        let profiles = initial_local_profiles(&default, &presets, |s| s == "bash" || s == "zsh");
        assert_eq!(
            profiles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["bash", "zsh"]
        );
        assert_eq!(profiles[0].id, "conn-local-shell");
        assert_eq!(profiles[0].shell.as_deref(), Some("bash"));
        assert_eq!(profiles[1].id, "conn-local-zsh");
        let path_only = initial_local_profiles(&default, &presets, |s| s == "/missing/bash");
        assert_eq!(path_only.len(), 1);
        assert_eq!(path_only[0].shell, default.shell);
        assert!(initial_local_profiles(&default, &presets, |_| false).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn shell_availability_checks_path_executable_and_real_files() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bash");
        std::fs::write(&path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(!local_shell_available("bash", dir.path().as_os_str()));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(local_shell_available("bash", dir.path().as_os_str()));
        assert!(local_shell_available(
            path.to_str().unwrap(),
            std::ffi::OsStr::new("")
        ));
        assert!(!local_shell_available("dash", dir.path().as_os_str()));
        assert!(!local_shell_available(
            dir.path().to_str().unwrap(),
            std::ffi::OsStr::new("")
        ));
    }

    #[test]
    fn preset_mapping_handles_windows_and_nonstandard_default_shells() {
        let mut default = ConnectionProfile::local_default();
        default.name = "CMD.EXE".into();
        default.shell = Some(r"C:\Windows\System32\cmd.exe".into());
        let windows = initial_local_profiles(
            &default,
            &[("cmd", "cmd.exe"), ("powershell", "powershell.exe")],
            |_| true,
        );
        assert_eq!(windows[0].id, "conn-local-shell");
        assert_eq!(windows[0].shell, default.shell);
        assert_eq!(windows[1].id, "conn-local-powershell");
        assert_eq!(windows[1].shell.as_deref(), Some("powershell.exe"));
        default.name = "fish".into();
        default.shell = Some("/usr/bin/fish".into());
        let unix = initial_local_profiles(
            &default,
            &[("bash", "bash"), ("dash", "dash"), ("zsh", "zsh")],
            |_| true,
        );
        assert!(
            unix.iter()
                .all(|p| p.id != default.id && p.shell.as_deref() != default.shell.as_deref())
        );
    }

    fn explorer_fixture() -> ExplorerTree {
        let mut tree = ExplorerTree {
            profiles: vec![ConnectionProfile::local_default()],
            ..ExplorerTree::default()
        };
        tree.folders.extend([
            SessionFolder {
                id: "folder-prod".into(),
                name: "LAN & Cluster".into(),
                parent_id: None,
                collapsed: true,
            },
            SessionFolder {
                id: "folder-edge".into(),
                name: "Hardware & Edge".into(),
                parent_id: None,
                collapsed: true,
            },
        ]);
        for (id, name) in [("test-ssh-gateway", "gateway"), ("test-ssh-nuc", "NUC")] {
            let mut profile = ConnectionProfile::local_default();
            profile.id = id.into();
            profile.name = name.into();
            profile.transport = TransportKind::Ssh;
            profile.folder_id = Some("folder-prod".into());
            tree.profiles.push(profile);
        }
        tree
    }

    #[test]
    fn explorer_tree_counts_and_filters_sessions() {
        let tree = explorer_fixture();
        let counts = tree.folder_counts();
        assert_eq!(counts.get("folder-local"), Some(&1));
        assert_eq!(counts.get("folder-prod"), Some(&2));
        assert_eq!(tree.filter_profiles("gateway").len(), 1);
        assert_eq!(tree.filter_profiles("SSH").len(), 2);
    }

    #[test]
    fn explorer_moves_prevent_cycles_and_preserve_identity() {
        let mut t = explorer_fixture();
        assert!(!t.can_move_folder_into("folder-shell", "folder-local"));
        assert!(!t.can_move_folder_into("folder-shell", "folder-shell"));
        assert!(t.can_move_folder_into("folder-local", "folder-edge"));
        assert!(t.can_move_profile_into("conn-local-shell", "folder-prod"));
        assert!(!t.can_move_profile_into("conn-local-shell", "folder-local"));
        assert!(!t.move_folder_into("folder-shell", "folder-local"));
        assert!(!t.move_folder_into("folder-shell", "folder-shell"));
        assert!(!t.move_folder_into("folder-local", "missing"));
        assert!(t.move_profile_into("conn-local-shell", "folder-prod"));
        assert_eq!(
            t.profiles
                .iter()
                .find(|p| p.id == "conn-local-shell")
                .unwrap()
                .folder_id
                .as_deref(),
            Some("folder-prod")
        );
        assert!(!t.move_profile_into("conn-local-shell", "folder-prod"));
        assert!(t.move_folder_into("folder-local", "folder-edge"));
        assert_eq!(
            t.folders
                .iter()
                .find(|f| f.id == "folder-local")
                .unwrap()
                .parent_id
                .as_deref(),
            Some("folder-edge")
        );
        assert!(
            !t.folders
                .iter()
                .find(|f| f.id == "folder-edge")
                .unwrap()
                .collapsed
        );
    }

    #[test]
    fn explorer_duplicate_and_delete_keep_subtrees_and_ids_independent() {
        let mut tree = explorer_fixture();
        tree.folders.push(SessionFolder {
            id: "nested".into(),
            name: "Nested".into(),
            parent_id: Some("folder-local".into()),
            collapsed: false,
        });
        let mut nested = ConnectionProfile::local_default();
        nested.id = "nested-profile".into();
        nested.folder_id = Some("nested".into());
        tree.add_profile(nested);
        let copy = tree.duplicate_folder("folder-local").expect("copy folder");
        let copied_ids = tree.descendant_folder_ids(&copy);
        assert_eq!(copied_ids.len(), 2);
        let copied_profiles: Vec<_> = tree
            .profiles
            .iter()
            .filter(|p| {
                p.folder_id
                    .as_ref()
                    .is_some_and(|id| copied_ids.contains(id))
            })
            .collect();
        assert_eq!(copied_profiles.len(), 2);
        assert!(
            copied_profiles
                .iter()
                .all(|p| p.id != "nested-profile" && p.id != "conn-local-shell")
        );
        let duplicated = tree
            .duplicate_profile("conn-local-shell")
            .expect("copy profile");
        assert_ne!(duplicated, "conn-local-shell");
        assert!(tree.delete_folder_subtree(&copy));
        assert!(tree.folders.iter().all(|f| !copied_ids.contains(&f.id)));
        assert!(tree.profiles.iter().all(|p| {
            !p.folder_id
                .as_ref()
                .is_some_and(|id| copied_ids.contains(id))
        }));
        assert!(tree.profiles.iter().any(|p| p.id == "nested-profile"));
        assert!(tree.profiles.iter().any(|p| p.id == duplicated));
        assert!(!tree.delete_folder_subtree("missing"));
    }

    #[test]
    fn editing_saved_profile_does_not_retarget_an_open_terminal() {
        let mut running = ConnectionProfile::local_default();
        let original = running.clone();
        let mut saved = running.clone();
        saved.transport = TransportKind::Ssh;
        saved.host = "remote.example".into();
        saved.port = 2222;
        saved.shell = None;
        saved.initial_cwd = None;
        saved.name = "renamed".into();
        saved.favorite = true;
        running.sync_display_metadata_from(&saved);
        assert_eq!(running.name, "renamed");
        assert!(running.favorite);
        assert_eq!(running.transport, original.transport);
        assert_eq!(running.host, original.host);
        assert_eq!(running.port, original.port);
        assert_eq!(running.shell, original.shell);
        assert_eq!(running.initial_cwd, original.initial_cwd);
    }

    #[test]
    fn folder_picker_is_hierarchical_independent_and_counts_descendant_sessions() {
        let mut tree = ExplorerTree::default();
        let default_profiles = tree.profiles.len();
        tree.folders.push(SessionFolder {
            id: "child".into(),
            name: "Child".into(),
            parent_id: Some("folder-local".into()),
            collapsed: true,
        });
        let mut profile = ConnectionProfile::local_default();
        profile.id = "root-test".into();
        profile.folder_id = None;
        tree.profiles.push(profile);
        let expanded = tree.folder_picker_rows(&HashSet::new());
        assert_eq!(expanded[0].id, None);
        assert_eq!(expanded[0].session_count, tree.profiles.len());
        assert_eq!(
            expanded
                .iter()
                .find(|r| r.id.as_deref() == Some("folder-shell"))
                .unwrap()
                .session_count,
            default_profiles
        );
        let local_index = expanded
            .iter()
            .position(|r| r.id.as_deref() == Some("folder-local"))
            .unwrap();
        let child = &expanded[local_index + 1];
        assert_eq!(child.id.as_deref(), Some("child"));
        assert_eq!(
            child.parent.as_ref().unwrap().as_deref(),
            Some("folder-local")
        );
        assert_eq!(child.guides.len(), 2);
        assert_eq!(expanded[local_index].session_count, default_profiles);
        let folded = HashSet::from([Some("folder-local".to_owned())]);
        assert!(
            !tree
                .folder_picker_rows(&folded)
                .iter()
                .any(|r| r.id.as_deref() == Some("child"))
        );
        assert_eq!(tree.folder_picker_rows(&HashSet::from([None])).len(), 1);
        assert!(
            tree.folders
                .iter()
                .find(|f| f.id == "folder-local")
                .unwrap()
                .collapsed
        );
    }

    #[test]
    fn local_file_scope_is_never_inferred_from_remote_transport() {
        assert!(TransportKind::Local.permits_local_filer());
        for transport in [
            TransportKind::Telnet,
            TransportKind::RawTcp,
            TransportKind::Serial,
        ] {
            assert!(
                !transport.permits_local_filer(),
                "{transport:?} must not use local paths"
            );
        }
    }

    #[test]
    fn generation_filter_rejects_old_output_and_old_exit_events() {
        assert!(current_byte_event(WorkerByteEvent::PtyOutput(1, b"stale".to_vec()), 2).is_none());
        assert!(current_byte_event(WorkerByteEvent::PtyEof(1, Some(0)), 2).is_none());
        assert!(current_byte_event(WorkerByteEvent::TcpConnected(1), 2).is_none());
        assert!(current_byte_event(WorkerByteEvent::TcpReadClosed(1), 2).is_none());
        assert!(current_byte_event(WorkerByteEvent::TcpError(1, "old error".into()), 2).is_none());
        assert!(matches!(
            current_byte_event(WorkerByteEvent::PtyOutput(2, b"new".to_vec()), 2),
            Some(WorkerByteEvent::PtyOutput(2, _))
        ));
        assert!(matches!(
            current_byte_event(WorkerByteEvent::PtyEof(2, Some(7)), 2),
            Some(WorkerByteEvent::PtyEof(2, Some(7)))
        ));
    }

    #[test]
    fn retained_export_is_queued_on_worker_and_remains_available_after_disconnect() {
        let session = TerminalSessionHandle::spawn(
            "export-test",
            ConnectionProfile::local_default(),
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            false,
        )
        .unwrap();
        let first = session
            .export_retained_text()
            .recv_blocking()
            .unwrap()
            .unwrap();
        assert!(first.contains("Simulated endpoint"));
        let ansi = session
            .export_retained_ansi()
            .recv_blocking()
            .unwrap()
            .unwrap();
        assert!(ansi.contains("Simulated endpoint"));
        assert!(ansi.ends_with("\x1b[0m"));
        session.disconnect();
        let second = session
            .export_retained_text()
            .recv_blocking()
            .unwrap()
            .unwrap();
        assert!(second.contains("Simulated endpoint"));
        session.shutdown();
        let closed = session.export_retained_text();
        assert!(closed.recv_blocking().is_err());
    }

    #[test]
    fn select_all_capture_matches_viewport_and_rejects_full_queue() {
        let session = TerminalSessionHandle::spawn(
            "all-capture",
            ConnectionProfile::local_default(),
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            false,
        )
        .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !session.is_alive() {
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(5));
        }
        session.send_raw(b"capture-marker");
        let (frame, text) = session
            .capture_all_selection()
            .recv_blocking()
            .unwrap()
            .unwrap();
        assert!(text.contains("capture-marker"));
        assert!(
            frame
                .rows
                .iter()
                .any(|row| row.text.contains("capture-marker"))
        );
        let row = frame
            .rows
            .iter()
            .position(|row| row.text.contains("capture-marker"))
            .unwrap() as u16;
        let line = session
            .capture_logical_line(frame.clone(), row)
            .recv_blocking()
            .unwrap()
            .unwrap();
        assert!(line.contains("capture-marker"));
        session.send_raw(b"\x1b[2J\x1b[Hmodified");
        let stale = session
            .capture_logical_line(frame.clone(), row)
            .recv_blocking()
            .unwrap();
        assert!(stale.unwrap_err().contains("changed"));
        let (tx, _rx) = async_channel::bounded(1);
        tx.try_send(SessionCommand::ClearScreen).unwrap();
        let mut blocked = session.clone();
        blocked.cmd_tx = tx;
        let error = blocked
            .capture_all_selection()
            .recv_blocking()
            .unwrap()
            .unwrap_err();
        assert!(error.contains("queue is full"));
        let error = blocked
            .capture_logical_line(frame, row)
            .recv_blocking()
            .unwrap()
            .unwrap_err();
        assert!(error.contains("queue is full"));
        session.shutdown();
    }

    #[test]
    fn full_command_queue_rejects_and_lifecycle_remains_available() {
        let session = TerminalSessionHandle::spawn(
            "queue-test",
            ConnectionProfile::local_default(),
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            false,
        )
        .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !session.is_alive() {
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(5));
        }
        // Replace only the producer queue: the real worker cannot drain this full queue.
        // Lifecycle uses a separate shared mailbox observed by the real worker.
        let (tx, _rx) = async_channel::bounded(1);
        tx.try_send(SessionCommand::ClearScreen).unwrap();
        let mut saturated = session.clone();
        saturated.cmd_tx = tx;
        saturated.send_raw(b"not queued");
        assert!(saturated.input_budget.lock().items == 0);
        let result = saturated.export_retained_text().recv_blocking().unwrap();
        assert!(result.unwrap_err().contains("full"));
        saturated.disconnect();
        while session.runtime_state() != SessionRuntimeState::Disconnected {
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(5));
        }
        saturated.shutdown();
    }

    #[test]
    fn shutdown_cannot_be_overwritten_by_later_reconnect() {
        // Prevent the live worker from racing this mailbox-specific check.
        let session = TerminalSessionHandle::spawn(
            "priority-test",
            ConnectionProfile::local_default(),
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            false,
        )
        .unwrap();
        let lifecycle = Arc::new(Mutex::new(None));
        let mut isolated = session.clone();
        isolated.lifecycle = lifecycle.clone();
        isolated.shutdown();
        isolated.reconnect();
        isolated.disconnect();
        assert!(matches!(*lifecycle.lock(), Some(SessionCommand::Shutdown)));
        session.shutdown();
    }

    #[test]
    fn input_budget_limits_items_and_bytes_and_releases_reservations() {
        let mut budget = InputBudget::default();
        assert!(!budget.reserve(INPUT_MAX_ITEM_BYTES + 1));
        for _ in 0..INPUT_MAX_QUEUED {
            assert!(budget.reserve(0));
        }
        assert!(!budget.reserve(0));
        for _ in 0..INPUT_MAX_QUEUED {
            budget.release(0);
        }
        for _ in 0..(INPUT_MAX_BYTES / INPUT_MAX_ITEM_BYTES) {
            assert!(budget.reserve(INPUT_MAX_ITEM_BYTES));
        }
        assert!(!budget.reserve(1));
        budget.release(INPUT_MAX_ITEM_BYTES);
        assert!(budget.reserve(1));
    }

    #[test]
    fn input_over_limit_is_visible_and_does_not_echo_payload() {
        let session = TerminalSessionHandle::spawn(
            "input-limit",
            ConnectionProfile::local_default(),
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            false,
        )
        .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !session.is_alive() {
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        session.send_raw(vec![b'Z'; INPUT_MAX_ITEM_BYTES + 1]);
        loop {
            let snap = session.snapshot();
            if snap
                .rows
                .iter()
                .any(|row| row.text.contains("Input queue full"))
            {
                assert!(!snap.rows.iter().any(|row| row.text.contains("ZZZZZZZZ")));
                break;
            }
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        session.shutdown();
    }

    #[test]
    fn delayed_input_lease_cannot_cross_a_reconnect() {
        let session = TerminalSessionHandle::spawn(
            "lease",
            ConnectionProfile::local_default(),
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            false,
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while session.input_lease().is_none() {
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        let old = session.input_lease().unwrap();
        session.reconnect();
        assert!(!old.is_current());
        assert!(!old.try_send_raw(b"OLD_LEASE_MARKER".to_vec()));
        assert!(session.input_lease().is_none());
        let new = loop {
            if let Some(lease) = session.input_lease() {
                break lease;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        };
        assert!(new.try_send_raw(b"NEW_LEASE_MARKER".to_vec()));
        loop {
            let snap = session.snapshot();
            if snap
                .rows
                .iter()
                .any(|row| row.text.contains("NEW_LEASE_MARKER"))
            {
                assert!(
                    !snap
                        .rows
                        .iter()
                        .any(|row| row.text.contains("OLD_LEASE_MARKER"))
                );
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        session.shutdown();
    }

    #[test]
    fn recent_capture_is_bounded_and_stale_lease_is_rejected() {
        let session = TerminalSessionHandle::spawn(
            "recent-capture",
            ConnectionProfile::local_default(),
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            false,
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let lease = loop {
            if let Some(lease) = session.input_lease() {
                break lease;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        };
        let value = lease.capture_recent(200).recv_blocking().unwrap().unwrap();
        assert!(value.text.contains("Simulated endpoint"));
        assert!(value.text.len() <= 48 * 1024);
        assert!(lease.capture_recent(2001).recv_blocking().unwrap().is_err());
        session.reconnect();
        assert!(lease.capture_recent(20).recv_blocking().unwrap().is_err());
        session.shutdown();
    }
    #[test]
    fn authoritative_state_survives_full_event_queue() {
        let status = SessionStatus::new();
        let (tx, rx) = async_channel::bounded(1);
        assert_eq!(status.get(), SessionRuntimeState::Connecting);
        tx.try_send(SessionEvent::Bell).unwrap();
        status.set(SessionRuntimeState::Online, &tx);
        assert_eq!(status.get(), SessionRuntimeState::Online);
        assert!(matches!(rx.try_recv(), Ok(SessionEvent::Bell)));
        status.set(SessionRuntimeState::Disconnected, &tx);
        assert_eq!(status.get(), SessionRuntimeState::Disconnected);
        assert!(matches!(
            rx.try_recv(),
            Ok(SessionEvent::StateChanged(
                SessionRuntimeState::Disconnected
            ))
        ));
    }

    #[test]
    fn failed_local_start_never_reports_online_or_echoes_input() {
        let mut profile = ConnectionProfile::local_default();
        profile.shell = Some("/metroterm-no-such-executable-test".into());
        let session = TerminalSessionHandle::spawn(
            "failed-local",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        assert!(!session.is_alive());
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while session.runtime_state() == SessionRuntimeState::Connecting {
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(session.runtime_state(), SessionRuntimeState::Disconnected);
        assert!(!session.is_alive());
        session.send_raw(b"must_not_echo_7349");
        thread::sleep(Duration::from_millis(60));
        assert!(
            !session
                .snapshot()
                .rows
                .iter()
                .any(|r| r.text.contains("must_not_echo_7349"))
        );
        session.shutdown();
    }

    #[cfg(unix)]
    #[test]
    fn old_reader_output_and_eof_cannot_change_reconnected_session() {
        fn wait_for(mut condition: impl FnMut() -> bool) {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !condition() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "session test timed out"
                );
                thread::sleep(Duration::from_millis(10));
            }
        }
        let mut profile = ConnectionProfile::local_default();
        profile.shell = Some("/bin/sh".into());
        let session = TerminalSessionHandle::spawn(
            "stale-reader",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        wait_for(|| session.is_alive());
        let old_pid = session.child_pid.load(Ordering::Relaxed);
        // The surviving child keeps the old slave PTY open after the shell is killed.
        // The marker is assembled by printf, so the echoed command is not a match.
        let marker_dir = tempfile::tempdir().unwrap();
        let marker = marker_dir.path().join("old-reader-ran");
        let command = format!(
            "stty -echo; (trap '' HUP; sleep 1; : > '{}'; printf 'OLD_%s_END\\n' STALE) & printf 'READY_%s_END\\n' MARK\n",
            marker.display()
        );
        session.send_raw(command.into_bytes());
        wait_for(|| {
            session
                .snapshot()
                .rows
                .iter()
                .any(|r| r.text.contains("READY_MARK_END"))
        });
        session.reconnect();
        wait_for(|| session.is_alive() && session.child_pid.load(Ordering::Relaxed) != old_pid);
        session.send_raw(b"printf 'NEW_%s_END\\n' LIVE\n");
        wait_for(|| {
            session
                .snapshot()
                .rows
                .iter()
                .any(|r| r.text.contains("NEW_LIVE_END"))
        });
        wait_for(|| marker.exists());
        thread::sleep(Duration::from_millis(300));
        assert!(
            session.is_alive(),
            "old EOF must not disconnect the new PTY"
        );
        assert!(
            !session
                .snapshot()
                .rows
                .iter()
                .any(|r| r.text.contains("OLD_STALE_END")),
            "old PTY output must be ignored"
        );
        session.shutdown();
    }

    #[cfg(unix)]
    #[test]
    fn stalled_local_pty_input_does_not_block_disconnect_or_reconnect() {
        let mut profile = ConnectionProfile::local_default();
        profile.shell = Some("/bin/sh".into());
        let session = TerminalSessionHandle::spawn(
            "stalled-pty",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let wait = |f: &dyn Fn() -> bool| {
            let until = std::time::Instant::now() + Duration::from_secs(5);
            while !f() {
                assert!(std::time::Instant::now() < until, "timed out");
                thread::sleep(Duration::from_millis(10));
            }
        };
        wait(&|| session.is_alive());
        let old_pid = session.child_pid.load(Ordering::Relaxed);
        session.send_raw(b"stty -echo; printf 'BLOCK_READY\\n'; exec sleep 30\n");
        wait(&|| {
            session
                .snapshot()
                .rows
                .iter()
                .any(|r| r.text.contains("BLOCK_READY"))
        });
        for _ in 0..140 {
            session.send_raw(vec![b'X'; 64 * 1024]);
        }
        session.disconnect();
        wait(&|| session.runtime_state() == SessionRuntimeState::Disconnected);
        session.reconnect();
        wait(&|| {
            session.is_alive()
                && session.child_pid.load(Ordering::Relaxed) != 0
                && session.child_pid.load(Ordering::Relaxed) != old_pid
        });
        session.send_raw(b"printf 'RECOVER_%s\\n' OK\n");
        wait(&|| {
            session
                .snapshot()
                .rows
                .iter()
                .any(|r| r.text.contains("RECOVER_OK"))
        });
        session.shutdown();
    }

    #[test]
    fn kitty_key_press_and_release_reach_tcp_transport() {
        use std::net::TcpListener;
        use std::sync::mpsc;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (result_tx, result_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            socket.write_all(b"\x1b[>11uKITTY_READY").unwrap();
            let mut bytes = [0; 14];
            socket.read_exact(&mut bytes).unwrap();
            result_tx.send(bytes).unwrap();
        });
        let mut profile = ConnectionProfile::local_default();
        profile.transport = TransportKind::RawTcp;
        profile.host = "127.0.0.1".into();
        profile.port = port;
        let session = TerminalSessionHandle::spawn(
            "kitty-tcp",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !session
            .snapshot()
            .rows
            .iter()
            .any(|row| row.text.contains("KITTY_READY"))
        {
            assert!(std::time::Instant::now() < until, "kitty mode timed out");
            thread::sleep(Duration::from_millis(10));
        }
        let mut input = VtKeyInput {
            key: "a".into(),
            text: Some("a".into()),
            modifiers: metroterm_vt::VtModifiers::default(),
            action: metroterm_vt::VtKeyAction::Press,
        };
        session.send_key(input.clone());
        input.action = metroterm_vt::VtKeyAction::Release;
        session.send_key(input);
        assert_eq!(
            &result_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            b"\x1b[97u\x1b[97;1:3u"
        );
        session.shutdown();
        server.join().unwrap();
    }

    #[test]
    fn synchronized_output_timeout_flushes_text_and_replies_over_tcp() {
        use std::net::TcpListener;
        use std::sync::mpsc;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (result_tx, result_rx) = mpsc::channel();
        let (continue_tx, continue_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            socket.write_all(b"\x1b[H\x1b[?2026hHOLD\x1b[6n").unwrap();
            let mut reply = [0; 6];
            socket.read_exact(&mut reply).unwrap();
            result_tx.send(reply).unwrap();
            continue_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        let mut profile = ConnectionProfile::local_default();
        profile.transport = TransportKind::RawTcp;
        profile.host = "127.0.0.1".into();
        profile.port = port;
        let session = TerminalSessionHandle::spawn(
            "sync-timeout-tcp",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        assert_eq!(
            &result_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            b"\x1b[1;5R"
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !session
            .snapshot()
            .rows
            .iter()
            .any(|row| row.text.contains("HOLD"))
        {
            assert!(
                std::time::Instant::now() < deadline,
                "synchronized text was not published"
            );
            thread::sleep(Duration::from_millis(10));
        }
        continue_tx.send(()).unwrap();
        session.shutdown();
        server.join().unwrap();
    }

    #[test]
    fn kitty_image_and_coordinate_deletion_reach_session_snapshots_over_tcp() {
        use std::net::TcpListener;
        use std::sync::mpsc;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (continue_tx, continue_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            // Fragment the APC across transport writes to exercise the streaming path.
            socket
                .write_all(b"\x1b[2;3H\x1b_Ga=T,i=31,f=32,s=1,")
                .unwrap();
            socket
                .write_all(b"v=1,c=2,r=2,C=1,q=2;/wAA/w==\x1b\\")
                .unwrap();
            continue_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            socket
                .write_all(b"\x1b_Ga=d,d=P,x=4,y=3,q=2\x1b\\KITTY_DELETED")
                .unwrap();
            continue_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        });
        let mut profile = ConnectionProfile::local_default();
        profile.transport = TransportKind::RawTcp;
        profile.host = "127.0.0.1".into();
        profile.port = port;
        let session = TerminalSessionHandle::spawn(
            "kitty-image-tcp",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while session.snapshot().images.len() != 1 {
            assert!(
                std::time::Instant::now() < deadline,
                "image did not reach the snapshot"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let image = session.snapshot().images[0].clone();
        assert_eq!((image.viewport_col, image.viewport_row), (2, 1));
        assert_eq!(&image.pixels.bgra[..4], &[0, 0, 255, 255]);
        continue_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let frame = session.snapshot();
            if frame.images.is_empty()
                && frame.rows.iter().any(|r| r.text.contains("KITTY_DELETED"))
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "deletion did not reach the snapshot"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            &image.pixels.bgra[..4],
            &[0, 0, 255, 255],
            "old snapshots keep pixels alive"
        );
        continue_tx.send(()).unwrap();
        session.shutdown();
        server.join().unwrap();
    }

    #[test]
    fn focus_reports_use_live_mode_and_reach_tcp_transport() {
        use std::net::TcpListener;
        use std::sync::mpsc;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (result_tx, result_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            socket.write_all(b"\x1b[?1004hFOCUS_ON").unwrap();
            let mut focus = [0; 6];
            socket.read_exact(&mut focus).unwrap();
            socket.write_all(b"\x1b[?1004lFOCUS_OFF").unwrap();
            let mut marker = [0; 1];
            socket.read_exact(&mut marker).unwrap();
            result_tx.send((focus, marker)).unwrap();
        });
        let mut profile = ConnectionProfile::local_default();
        profile.transport = TransportKind::RawTcp;
        profile.host = "127.0.0.1".into();
        profile.port = port;
        let session = TerminalSessionHandle::spawn(
            "focus-tcp",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let wait_mode = |enabled: bool| {
            let until = std::time::Instant::now() + Duration::from_secs(5);
            while session.snapshot().modes.focus_events != enabled || !session.is_alive() {
                assert!(std::time::Instant::now() < until, "focus mode timed out");
                thread::sleep(Duration::from_millis(10));
            }
        };
        wait_mode(true);
        session.send_focus(true);
        session.send_focus(false);
        wait_mode(false);
        session.send_focus(true);
        session.send_raw(b"X");
        let (focus, marker) = result_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(&focus, b"\x1b[I\x1b[O");
        assert_eq!(&marker, b"X");
        session.shutdown();
        server.join().unwrap();
    }

    #[test]
    fn tcp_roundtrip_half_close_and_reconnect_are_real_and_isolated() {
        use std::net::{Shutdown, TcpListener};
        use std::sync::mpsc;
        fn wait_for(mut f: impl FnMut() -> bool) {
            let until = std::time::Instant::now() + Duration::from_secs(5);
            while !f() {
                assert!(std::time::Instant::now() < until, "session timed out");
                thread::sleep(Duration::from_millis(10));
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (received_tx, received_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            first
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            first.write_all(b"SERVER_FIRST\r\n").unwrap();
            first.shutdown(Shutdown::Write).unwrap();
            let mut bytes = [0; 5];
            first.read_exact(&mut bytes).unwrap();
            received_tx.send(bytes).unwrap();
            let (mut second, _) = listener.accept().unwrap();
            second.write_all(b"SERVER_SECOND\r\n").unwrap();
            thread::sleep(Duration::from_millis(100));
        });
        let mut profile = ConnectionProfile::local_default();
        profile.transport = TransportKind::RawTcp;
        profile.host = "127.0.0.1".into();
        profile.port = port;
        let session = TerminalSessionHandle::spawn(
            "tcp-test",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let has_text = |needle: &str| {
            session
                .snapshot()
                .rows
                .iter()
                .any(|r| r.text.contains(needle))
        };
        wait_for(|| {
            session.runtime_state() == SessionRuntimeState::ReadClosed
                && has_text("SERVER_FIRST")
                && has_text("local input remains enabled")
        });
        session.send_raw(vec![0x00, 0xff, 0x41, 0x0d, 0x0a]);
        assert_eq!(
            received_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            [0x00, 0xff, 0x41, 0x0d, 0x0a]
        );
        session.reconnect();
        wait_for(|| session.is_alive() && has_text("SERVER_SECOND"));
        session.disconnect();
        wait_for(|| session.runtime_state() == SessionRuntimeState::Disconnected);
        session.shutdown();
        server.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn disconnect_reaps_a_child_that_ignores_hup() {
        let mut profile = ConnectionProfile::local_default();
        profile.shell = Some("/bin/sh".into());
        let session = TerminalSessionHandle::spawn(
            "ignore-hup",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        let wait = |condition: &dyn Fn() -> bool| {
            while !condition() {
                assert!(std::time::Instant::now() < until, "timed out");
                thread::sleep(Duration::from_millis(10));
            }
        };
        wait(&|| session.is_alive());
        let pid = session.child_pid.load(Ordering::Relaxed);
        session.send_raw(b"trap '' HUP; printf 'IGNORE_READY\\n'; exec sleep 30\n");
        wait(&|| {
            session
                .snapshot()
                .rows
                .iter()
                .any(|row| row.text.contains("IGNORE_READY"))
        });
        session.disconnect();
        wait(&|| session.runtime_state() == SessionRuntimeState::Disconnected);
        wait(&|| {
            // SAFETY: signal zero checks whether this known child PID exists.
            unsafe {
                libc::kill(pid as i32, 0) == -1
                    && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            }
        });
        session.shutdown();
    }

    #[test]
    fn queued_old_input_is_not_sent_to_reconnected_tcp_session() {
        use std::net::TcpListener;
        use std::sync::mpsc;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (received, rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (_first, _) = listener.accept().unwrap();
            let (mut second, _) = listener.accept().unwrap();
            second
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = [0; 3];
            second.read_exact(&mut bytes).unwrap();
            received.send(bytes).unwrap();
        });
        let mut profile = ConnectionProfile::local_default();
        profile.transport = TransportKind::RawTcp;
        profile.host = "127.0.0.1".into();
        profile.port = port;
        let session = TerminalSessionHandle::spawn(
            "tcp-stale-input",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !session.is_alive() {
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        session.reconnect();
        // Simulate a producer that captured epoch zero before reconnect but enqueued later.
        session.send_input(SessionCommand::WriteRaw(0, b"OLD".to_vec()));
        while !session.is_alive()
            || session
                .snapshot()
                .rows
                .iter()
                .all(|r| !r.text.contains("reconnecting"))
        {
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        // Also enqueue old data after the new connection is fully online.
        session.send_input(SessionCommand::WriteRaw(0, b"OLD".to_vec()));
        session.send_raw(b"NEW");
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), *b"NEW");
        session.shutdown();
        server.join().unwrap();
    }

    #[test]
    fn tcp_disconnect_closes_only_its_own_socket() {
        use std::net::TcpListener;
        use std::sync::mpsc;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            let (mut second, _) = listener.accept().unwrap();
            first
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            second
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut byte = [0; 1];
            assert_eq!(first.read(&mut byte).unwrap(), 0);
            tx.send(()).unwrap();
            second.read_exact(&mut byte).unwrap();
            assert_eq!(byte, [b'Z']);
        });
        let mut profile = ConnectionProfile::local_default();
        profile.transport = TransportKind::RawTcp;
        profile.host = "127.0.0.1".into();
        profile.port = port;
        let first = TerminalSessionHandle::spawn(
            "tcp-first",
            profile.clone(),
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !first.is_alive() {
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        let second = TerminalSessionHandle::spawn(
            "tcp-second",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        while !second.is_alive() {
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        first.disconnect();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!first.is_alive());
        assert!(second.is_alive());
        second.send_raw(b"Z");
        server.join().unwrap();
        first.shutdown();
        second.shutdown();
    }

    #[test]
    fn tcp_proxy_password_prompt_is_ephemeral_and_generation_bound() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let request = read_http_request_head(&mut socket);
            let req = std::str::from_utf8(&request).unwrap();
            assert!(req.starts_with("CONNECT target.invalid:3333 HTTP/1.1\r\n"));
            assert!(req.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
            socket
                .write_all(b"HTTP/1.1 200 OK\r\n\r\nAUTH_PROXY_OK\r\n")
                .unwrap();
            thread::sleep(Duration::from_millis(200));
        });
        let mut profile = ConnectionProfile::local_default();
        profile.transport = TransportKind::RawTcp;
        profile.host = "target.invalid".into();
        profile.port = 3333;
        profile.proxy = ProxySpec::HttpConnect {
            host: "127.0.0.1".into(),
            port,
        };
        profile.proxy_username = Some("user".into());
        let serialized = serde_json::to_string(&profile).unwrap();
        // The secret value must not appear; the `ssh_remember_password` field name may.
        assert!(!serialized.contains("\"pass\""));
        let session = TerminalSessionHandle::spawn(
            "proxy-auth",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let prompt = loop {
            if let Ok(prompt) = session.ssh_password_prompts().try_recv() {
                break prompt;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        };
        assert!(
            matches!(&prompt.kind, SessionAuthPromptKind::ProxyPassword { proxy_host, username } if proxy_host == &format!("127.0.0.1:{port}") && username == "user")
        );
        assert!(session.answer_ssh_password(prompt, Some(zeroize::Zeroizing::new("pass".into()))));
        while !session
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains("AUTH_PROXY_OK"))
        {
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        session.shutdown();
        server.join().unwrap();

        let mut profile = ConnectionProfile::local_default();
        profile.transport = TransportKind::RawTcp;
        profile.host = "target.invalid".into();
        profile.port = 3333;
        profile.proxy = ProxySpec::HttpConnect {
            host: "127.0.0.1".into(),
            port: 1,
        };
        profile.proxy_username = Some("user".into());
        let session = TerminalSessionHandle::spawn(
            "proxy-cancel",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let prompt = loop {
            if let Ok(prompt) = session.ssh_password_prompts().try_recv() {
                break prompt;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        };
        session.disconnect();
        assert!(!session.answer_ssh_password(prompt, Some(zeroize::Zeroizing::new("pass".into()))));
        session.shutdown();
    }

    #[test]
    #[ignore = "requires isolated unlocked Secret Service"]
    fn stored_global_proxy_authenticates_tcp_and_telnet_without_prompt() {
        for transport in [TransportKind::RawTcp, TransportKind::Telnet] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let spec = ProxySpec::HttpConnect {
                host: "127.0.0.1".into(),
                port,
            };
            let id =
                proxy::save_global_password(&spec, "user", zeroize::Zeroizing::new("pass".into()))
                    .unwrap();
            let server = thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(8)))
                    .unwrap();
                let req = read_http_request_head(&mut socket);
                assert!(
                    std::str::from_utf8(&req)
                        .unwrap()
                        .contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n")
                );
                socket
                    .write_all(b"HTTP/1.1 200 OK\r\n\r\nSTORED_PROXY_OK\r\n")
                    .unwrap();
                thread::sleep(Duration::from_secs(1));
            });
            let mut profile = ConnectionProfile::local_default();
            profile.transport = transport;
            profile.host = "target.invalid".into();
            profile.port = 3333;
            profile.proxy = spec.clone();
            profile.proxy_username = Some("user".into());
            profile.use_global_proxy = true;
            profile.global_proxy_credential_id = Some(id.clone());
            let json = serde_json::to_string(&profile).unwrap();
            assert!(!json.contains(&id));
            assert!(!json.contains("\"pass\""));
            let session = TerminalSessionHandle::spawn(
                "stored-proxy",
                profile,
                TerminalGridSize::default(),
                TerminalScheme::dark(),
                true,
            )
            .unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !session
                .snapshot()
                .rows
                .iter()
                .any(|r| r.text.contains("STORED_PROXY_OK"))
            {
                assert!(
                    session.ssh_password_prompts().try_recv().is_err(),
                    "stored global credential unexpectedly prompted"
                );
                assert!(
                    std::time::Instant::now() < deadline,
                    "stored global proxy did not connect"
                );
                thread::sleep(Duration::from_millis(10));
            }
            session.shutdown();
            server.join().unwrap();
            proxy::delete_global_password(&spec, "user", &id).unwrap();
        }
    }

    #[test]
    #[ignore = "requires isolated unlocked Secret Service"]
    fn stored_global_socks5_authenticates_session_without_prompt() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let spec = ProxySpec::Socks5 {
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
        };
        let id = proxy::save_global_password(&spec, "user", zeroize::Zeroizing::new("pass".into()))
            .unwrap();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut methods = [0; 3];
            socket.read_exact(&mut methods).unwrap();
            assert_eq!(methods, [5, 1, 2]);
            socket.write_all(&[5, 2]).unwrap();
            let mut head = [0; 2];
            socket.read_exact(&mut head).unwrap();
            assert_eq!(head, [1, 4]);
            let mut username = [0; 4];
            socket.read_exact(&mut username).unwrap();
            assert_eq!(&username, b"user");
            let mut len = [0];
            socket.read_exact(&mut len).unwrap();
            assert_eq!(len[0], 4);
            let mut password = [0; 4];
            socket.read_exact(&mut password).unwrap();
            assert_eq!(&password, b"pass");
            socket.write_all(&[1, 0]).unwrap();
            let mut request = [0; 5];
            socket.read_exact(&mut request).unwrap();
            assert_eq!(&request[..4], &[5, 1, 0, 3]);
            let mut name_port = vec![0; request[4] as usize + 2];
            socket.read_exact(&mut name_port).unwrap();
            assert_eq!(&name_port[..request[4] as usize], b"target.invalid");
            socket.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
            socket.write_all(b"SOCKS_STORED_OK\r\n").unwrap();
            thread::sleep(Duration::from_secs(1));
        });
        let mut profile = ConnectionProfile::local_default();
        profile.transport = TransportKind::RawTcp;
        profile.host = "target.invalid".into();
        profile.port = 3333;
        profile.proxy = spec.clone();
        profile.proxy_username = Some("user".into());
        profile.use_global_proxy = true;
        profile.global_proxy_credential_id = Some(id.clone());
        let session = TerminalSessionHandle::spawn(
            "stored-socks",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !session
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains("SOCKS_STORED_OK"))
        {
            assert!(session.ssh_password_prompts().try_recv().is_err());
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        session.shutdown();
        server.join().unwrap();
        proxy::delete_global_password(&spec, "user", &id).unwrap();
    }

    #[test]
    #[ignore = "requires isolated unlocked Secret Service"]
    fn missing_global_proxy_credential_does_not_connect_directly_or_prompt() {
        let target = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let mut profile = ConnectionProfile::local_default();
        profile.transport = TransportKind::RawTcp;
        profile.host = "127.0.0.1".into();
        profile.port = target.local_addr().unwrap().port();
        profile.proxy = ProxySpec::HttpConnect {
            host: "127.0.0.1".into(),
            port: 1,
        };
        profile.proxy_username = Some("user".into());
        profile.use_global_proxy = true;
        profile.global_proxy_credential_id = Some("00000000000000000000000000000000".into());
        let session = TerminalSessionHandle::spawn(
            "missing-global-credential",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while session.runtime_state() != SessionRuntimeState::Disconnected {
            assert!(std::time::Instant::now() < deadline);
            assert!(session.ssh_password_prompts().try_recv().is_err());
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            target.accept().is_err(),
            "missing credential bypassed the proxy"
        );
        session.shutdown();
    }

    #[test]
    fn unresolved_global_proxy_never_connects_directly() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut profile = ConnectionProfile::local_default();
        profile.transport = TransportKind::RawTcp;
        profile.host = "127.0.0.1".into();
        profile.port = listener.local_addr().unwrap().port();
        profile.use_global_proxy = true;
        profile.proxy = ProxySpec::None;
        let session = TerminalSessionHandle::spawn(
            "global-unset",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while session.runtime_state() == SessionRuntimeState::Connecting {
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(session.runtime_state(), SessionRuntimeState::Disconnected);
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        session.shutdown();
    }

    #[test]
    fn tcp_session_uses_http_proxy_and_remote_dns() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let request = read_http_request_head(&mut socket);
            assert!(request.starts_with(b"CONNECT unresolvable.invalid:3333 HTTP/1.1\r\n"));
            socket
                .write_all(b"HTTP/1.1 200 OK\r\n\r\nPROXY_READY\r\n")
                .unwrap();
            let mut input = [0; 4];
            socket.read_exact(&mut input).unwrap();
            assert_eq!(&input, b"PING");
            socket.write_all(b"PROXY_REPLY\r\n").unwrap();
            thread::sleep(Duration::from_millis(100));
        });
        let mut profile = ConnectionProfile::local_default();
        profile.transport = TransportKind::RawTcp;
        profile.host = "unresolvable.invalid".into();
        profile.port = 3333;
        profile.proxy = ProxySpec::HttpConnect {
            host: "127.0.0.1".into(),
            port,
        };
        let session = TerminalSessionHandle::spawn(
            "proxy-test",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let has = |needle: &str| {
            session
                .snapshot()
                .rows
                .iter()
                .any(|row| row.text.contains(needle))
        };
        while !session.is_alive() || !has("PROXY_READY") {
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        session.send_raw(b"PING");
        while !has("PROXY_REPLY") {
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        session.shutdown();
        server.join().unwrap();
    }

    #[test]
    fn tcp_failure_and_proxy_never_report_online_or_connect_directly() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let mut profile = ConnectionProfile::local_default();
        profile.transport = TransportKind::RawTcp;
        profile.host = "127.0.0.1".into();
        profile.port = port;
        profile.proxy = ProxySpec::Socks5 {
            host: "127.0.0.1".into(),
            port: 1,
        };
        let session = TerminalSessionHandle::spawn(
            "tcp-proxy",
            profile.clone(),
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while session.runtime_state() == SessionRuntimeState::Connecting {
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(session.runtime_state(), SessionRuntimeState::Disconnected);
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        session.reconnect();
        thread::sleep(Duration::from_millis(100));
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        session.shutdown();
        drop(listener);
        profile.proxy = ProxySpec::None;
        let failed = TerminalSessionHandle::spawn(
            "tcp-refused",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while failed.runtime_state() == SessionRuntimeState::Connecting {
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(failed.runtime_state(), SessionRuntimeState::Disconnected);
        while !failed
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains("TCP connection error"))
        {
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        failed.shutdown();
    }

    #[test]
    fn tcp_local_echo_is_opt_in_and_old_profiles_default_to_off() {
        use std::net::TcpListener;
        let original = ConnectionProfile::local_default();
        let mut value = serde_json::to_value(&original).unwrap();
        value.as_object_mut().unwrap().remove("local_echo");
        value.as_object_mut().unwrap().remove("sftp_enabled");
        value.as_object_mut().unwrap().remove("ssh_auth");
        value.as_object_mut().unwrap().remove("ssh_jumps");
        value.as_object_mut().unwrap().remove("ssh_identity_file");
        value
            .as_object_mut()
            .unwrap()
            .remove("ssh_remember_password");
        value.as_object_mut().unwrap().remove("proxy_username");
        value
            .as_object_mut()
            .unwrap()
            .remove("proxy_remember_password");
        value.as_object_mut().unwrap().remove("proxy_credential_id");
        value.as_object_mut().unwrap().remove("use_global_proxy");
        value.as_object_mut().unwrap().remove("serial");
        let legacy: ConnectionProfile = serde_json::from_value(value).unwrap();
        assert!(!legacy.local_echo);
        assert!(legacy.sftp_enabled, "old profiles keep SFTP enabled");
        assert_eq!(legacy.ssh_auth, SshAuthPreference::Auto);
        assert!(legacy.ssh_jumps.is_empty());
        assert!(legacy.ssh_identity_file.is_none());
        assert!(!legacy.ssh_remember_password);
        assert!(legacy.proxy_username.is_none());
        assert!(!legacy.proxy_remember_password);
        assert!(legacy.proxy_credential_id.is_none());
        assert!(!legacy.use_global_proxy);
        assert_eq!(legacy.serial, serial::SerialSettings::default());
        for preference in [
            SshAuthPreference::Auto,
            SshAuthPreference::Agent,
            SshAuthPreference::Password,
            SshAuthPreference::PrivateKey,
            SshAuthPreference::KeyboardInteractive,
        ] {
            let mut p = legacy.clone();
            p.ssh_auth = preference;
            let json = serde_json::to_string(&p).unwrap();
            assert_eq!(
                serde_json::from_str::<ConnectionProfile>(&json)
                    .unwrap()
                    .ssh_auth,
                preference
            );
        }
        for echo in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut profile = original.clone();
            profile.transport = TransportKind::RawTcp;
            profile.host = "127.0.0.1".into();
            profile.port = listener.local_addr().unwrap().port();
            profile.local_echo = echo;
            let server = thread::spawn(move || {
                let (mut peer, _) = listener.accept().unwrap();
                peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut bytes = [0; 12];
                peer.read_exact(&mut bytes).unwrap();
                assert_eq!(&bytes, b"LOCAL_MARKER");
                thread::sleep(Duration::from_millis(300));
            });
            let session = TerminalSessionHandle::spawn(
                "tcp-echo",
                profile,
                TerminalGridSize::default(),
                TerminalScheme::dark(),
                true,
            )
            .unwrap();
            let until = std::time::Instant::now() + Duration::from_secs(5);
            while !session.is_alive() {
                assert!(std::time::Instant::now() < until);
                thread::sleep(Duration::from_millis(10));
            }
            session.send_raw(b"LOCAL_MARKER");
            thread::sleep(Duration::from_millis(100));
            assert_eq!(
                session
                    .snapshot()
                    .rows
                    .iter()
                    .any(|row| row.text.contains("LOCAL_MARKER")),
                echo
            );
            session.shutdown();
            server.join().unwrap();
        }
    }

    #[test]
    fn tcp_write_limit_is_reported_without_sending_partial_input() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_millis(500)))
                .unwrap();
            let mut data = [0; 16];
            assert!(peer.read(&mut data).is_err());
        });
        let mut profile = ConnectionProfile::local_default();
        profile.transport = TransportKind::RawTcp;
        profile.host = "127.0.0.1".into();
        profile.port = port;
        let session = TerminalSessionHandle::spawn(
            "tcp-limit",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !session.is_alive() {
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        session.send_raw(vec![b'a'; tcp::MAX_WRITE_BYTES + 1]);
        while !session
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains("64 KiB"))
        {
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        server.join().unwrap();
        session.shutdown();
    }

    #[test]
    fn reconnect_preserves_history_replaces_pty_and_leaves_other_session_running() {
        fn wait_for(mut condition: impl FnMut() -> bool) {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !condition() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "timed out waiting for session"
                );
                thread::sleep(Duration::from_millis(20));
            }
        }
        let mut profile = ConnectionProfile::local_default();
        profile.shell = Some("/bin/sh".to_owned());
        let start = |id| {
            TerminalSessionHandle::spawn(
                id,
                profile.clone(),
                TerminalGridSize::default(),
                TerminalScheme::dark(),
                true,
            )
            .unwrap()
        };
        let first = start("reconnect-first");
        let second = start("reconnect-second");
        wait_for(|| {
            first.child_pid.load(Ordering::Relaxed) != 0
                && second.child_pid.load(Ordering::Relaxed) != 0
        });
        let first_pid = first.child_pid.load(Ordering::Relaxed);
        let second_pid = second.child_pid.load(Ordering::Relaxed);
        first.send_raw(b"printf 'old_%s_marker\\n' OK\n");
        wait_for(|| {
            first
                .snapshot()
                .rows
                .iter()
                .any(|r| r.text.contains("old_OK_marker"))
        });
        first.reconnect();
        wait_for(|| {
            first.child_pid.load(Ordering::Relaxed) != 0
                && first.child_pid.load(Ordering::Relaxed) != first_pid
        });
        first.send_raw(b"printf 'new_%s_marker\\n' OK\n");
        wait_for(|| {
            first
                .snapshot()
                .rows
                .iter()
                .any(|r| r.text.contains("new_OK_marker"))
        });
        let snap = first.snapshot();
        assert!(snap.rows.iter().any(|r| r.text.contains("old_OK_marker")));
        assert!(snap.rows.iter().any(|r| r.text.contains("reconnecting")));
        assert_eq!(second.child_pid.load(Ordering::Relaxed), second_pid);
        second.send_raw(b"printf 'other_%s_marker\\n' OK\n");
        wait_for(|| {
            second
                .snapshot()
                .rows
                .iter()
                .any(|r| r.text.contains("other_OK_marker"))
        });
        first.disconnect();
        wait_for(|| !first.is_alive());
        first.reconnect();
        wait_for(|| first.is_alive() && first.child_pid.load(Ordering::Relaxed) != 0);
        first.send_raw(b"exit\n");
        wait_for(|| !first.is_alive());
        first.reconnect();
        wait_for(|| first.is_alive() && first.child_pid.load(Ordering::Relaxed) != 0);
        first.shutdown();
        second.shutdown();
    }

    #[test]
    fn search_mailbox_coalesces_and_close_survives_a_full_command_queue() {
        let session = TerminalSessionHandle::spawn(
            "search-mailbox",
            ConnectionProfile::local_default(),
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            false,
        )
        .unwrap();
        let mut isolated = session.clone();
        let (tx, _rx) = async_channel::bounded(1);
        tx.try_send(SessionCommand::ClearScreen).unwrap();
        isolated.cmd_tx = tx;
        isolated.pending_search = Arc::new(Mutex::new(None));
        for _ in 0..2000 {
            isolated.set_search("needle".into());
        }
        isolated.set_search(String::new());
        assert_eq!(isolated.pending_search.lock().as_deref(), Some(""));
        isolated.set_search("x".repeat(1025));
        assert_eq!(isolated.pending_search.lock().as_deref(), Some(""));
        session.shutdown();
    }

    #[cfg(unix)]
    #[test]
    fn pty_incremental_search_tracks_retained_output_and_navigation() {
        let mut profile = ConnectionProfile::local_default();
        profile.shell = Some("/bin/sh".to_owned());
        let handle = TerminalSessionHandle::spawn(
            "test-pty-search",
            profile,
            TerminalGridSize {
                cols: 40,
                rows: 5,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        fn wait(handle: &TerminalSessionHandle, stage: &str, mut predicate: impl FnMut() -> bool) {
            let end = std::time::Instant::now() + Duration::from_secs(8);
            while !predicate() {
                assert!(
                    std::time::Instant::now() < end,
                    "timed out at {stage}: search={:?} rows={:?}",
                    handle.snapshot().search,
                    handle
                        .snapshot()
                        .rows
                        .iter()
                        .map(|row| row.text.as_ref().to_owned())
                        .collect::<Vec<_>>()
                );
                thread::sleep(Duration::from_millis(15));
            }
        }
        handle.send_raw(br"for i in $(seq 1 18); do printf '\156\145\145\144\154\145\n'; done; printf 'SEARCH_END\n'
".to_vec());
        wait(&handle, "marker", || {
            handle
                .snapshot()
                .rows
                .iter()
                .any(|r| r.text.contains("SEARCH_END"))
        });
        handle.set_search("needle".into());
        wait(&handle, "matches", || {
            let s = handle.snapshot();
            s.search.query.as_ref() == "needle" && !s.search.pending && s.search.total == 18
        });
        let snap = handle.snapshot();
        assert!(snap.search.selected.is_some());
        let initial = snap.search.selected;
        handle.navigate_search(true);
        wait(&handle, "navigation", || {
            handle.snapshot().search.selected != initial
        });
        handle.set_search("xyz_does_not_exist".into());
        wait(&handle, "no matches", || {
            let s = handle.snapshot();
            s.search.query.as_ref() == "xyz_does_not_exist" && !s.search.pending
        });
        assert_eq!(handle.snapshot().search.total, 0);
        handle.set_search(String::new());
        wait(&handle, "close", || {
            handle.snapshot().search.query.is_empty()
        });
        handle.shutdown();
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "requires Python 3 and a real local PTY"]
    fn kitty_query_reply_reaches_real_pty_client() {
        let mut profile = ConnectionProfile::local_default();
        profile.shell = Some("/bin/sh".to_owned());
        let handle = TerminalSessionHandle::spawn(
            "kitty-query",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let script = r#"python3 - <<'PY'
import os,select,termios,tty,time
fd=os.open('/dev/tty',os.O_RDWR)
old=termios.tcgetattr(fd)
try:
 tty.setraw(fd)
 os.write(fd,b'\x1b_Ga=q,i=123,f=24,s=1,v=1;AAAA\x1b\\')
 data=b''
 end=time.monotonic()+3
 while time.monotonic()<end and b'\x1b\\' not in data:
  if select.select([fd],[],[],0.1)[0]: data+=os.read(fd,256)
finally:
 termios.tcsetattr(fd,termios.TCSADRAIN,old)
 os.close(fd)
print(('KITTY'+'_QUERY'+'_OK') if b'i=123;OK' in data else ('KITTY'+'_QUERY'+'_FAILED'))
PY
"#;
        handle.send_raw(script.as_bytes());
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        let mut success = false;
        while std::time::Instant::now() < deadline {
            let snap = handle.snapshot();
            if snap.rows.iter().any(|r| r.text.contains("KITTY_QUERY_OK")) {
                success = true;
                break;
            }
            if snap
                .rows
                .iter()
                .any(|r| r.text.contains("KITTY_QUERY_FAILED"))
            {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let snap = handle.snapshot();
        handle.shutdown();
        assert!(
            success,
            "client did not receive query response: {:?}",
            snap.rows
                .iter()
                .map(|r| r.text.as_ref())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn real_pty_session_roundtrips_through_libalacritty_terminal() {
        let mut profile = ConnectionProfile::local_default();
        profile.shell = Some("/bin/sh".to_owned());
        let handle = TerminalSessionHandle::spawn(
            "test-pty-1",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .expect("spawn pty session");

        handle.send_raw(b"printf 'ALACRITTY_PTY_OK\\n'\n");
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let mut matched = false;
        while std::time::Instant::now() < deadline {
            let snap = handle.snapshot();
            if snap
                .rows
                .iter()
                .any(|r| r.text.contains("ALACRITTY_PTY_OK"))
            {
                matched = true;
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        handle.shutdown();
        assert!(
            matched,
            "expected real PTY output parsed by alacritty_terminal"
        );
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn agent_foreground_termination_and_reconnect_are_generation_safe() {
        let mut profile = ConnectionProfile::local_default();
        profile.shell = Some("/bin/bash".to_owned());
        let session = TerminalSessionHandle::spawn(
            "agent-pty",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        assert!(wait_until(|| session.is_alive()));
        // The foreground process identifies as codex, but this is a harmless sleep fixture.
        session.send_raw(b"bash -c 'exec -a codex sleep 20'\r");
        assert!(
            wait_until(|| session.agent_status().is_some_and(|s| s.id == "codex")),
            "agent foreground was not detected"
        );
        session.send_raw(vec![3]);
        assert!(
            wait_until(|| session.agent_status().is_none()),
            "agent status survived foreground termination"
        );
        session.send_raw(b"bash -c 'exec -a codex sleep 20'\r");
        assert!(wait_until(|| session
            .agent_status()
            .is_some_and(|s| s.id == "codex")));
        session.disconnect();
        assert!(wait_until(|| !session.is_alive()));
        assert!(session.agent_status().is_none());
        session.reconnect();
        assert!(wait_until(|| session.is_alive()));
        assert!(
            session.agent_status().is_none(),
            "old agent leaked into reconnected generation"
        );
        session.shutdown();
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn agent_alert_requires_input_and_follows_real_pty_transitions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("codex");
        std::fs::write(&fake, "#!/bin/sh\nprintf '\\033]0;Codex\\007'\nread -r input\nprintf '\\033]0;⠋ Codex\\007'\nsleep 1\nprintf '\\033]0;Codex\\007'\nsleep 5\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut profile = ConnectionProfile::local_default();
        profile.shell = Some("/bin/bash".into());
        let session = TerminalSessionHandle::spawn(
            "agent-turn",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        assert!(wait_until(|| session.is_alive()));
        session.send_raw(format!("{}\r", fake.display()).into_bytes());
        assert!(wait_until(|| session
            .agent_status()
            .is_some_and(|s| s.id == "codex" && s.state == "idle")));
        assert!(!session.take_agent_alert(), "startup must be silent");
        session.send_raw(b"a private prompt\r".to_vec());
        assert!(wait_until(|| session
            .agent_status()
            .is_some_and(|s| s.state == "working")));
        assert!(wait_until(|| session
            .agent_status()
            .is_some_and(|s| s.state == "done")));
        assert!(
            session.take_agent_alert(),
            "submitted completed turn should alert"
        );
        assert!(
            !session.take_agent_alert(),
            "turn should alert at most once"
        );
        session.shutdown();
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn agent_waiting_alert_is_once_per_transition_in_real_pty() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("claude");
        let script = r#"#!/bin/sh
printf '\033]0;✳ Claude Code\007'
read -r input
ask() {
  printf '\033[H\033[2J\033]0;Claude Code\007'
  printf 'Bash command\r\n  rm -rf build\r\n Do you want to proceed?\r\n ❯ 1. Yes\r\n  2. Yes, and don\047t ask again\r\n  3. No\r\n Esc to cancel · Tab to amend · ctrl+e to explain\r\n'
}
ask
read -r input
ask
read -r input
printf '\033[H\033[2J\033]0;⠋ Claude Code\007'
read -r input
ask
read -r input
"#;
        std::fs::write(&fake, script).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut profile = ConnectionProfile::local_default();
        profile.shell = Some("/bin/bash".into());
        let session = TerminalSessionHandle::spawn(
            "agent-wait",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        assert!(wait_until(|| session.is_alive()));
        session.send_raw(format!("{}\r", fake.display()).into_bytes());
        assert!(wait_until(|| session
            .agent_status()
            .is_some_and(|s| s.id == "claude" && s.state == "idle")));
        assert!(!session.take_agent_alert());
        session.send_raw(b"request\r".to_vec());
        assert!(wait_until(|| session
            .agent_status()
            .is_some_and(|s| s.state == "blocked")));
        assert!(
            wait_until(|| session.take_agent_alert()),
            "blocked must enqueue alert"
        );
        thread::sleep(Duration::from_millis(800));
        assert!(
            !session.take_agent_alert(),
            "persistent blocked state repeats no alert"
        );
        session.send_raw(b"\r".to_vec());
        thread::sleep(Duration::from_millis(800));
        assert!(
            !session.take_agent_alert(),
            "same blocked screen redrawn stays silent"
        );
        session.send_raw(b"\r".to_vec());
        assert!(wait_until(|| session
            .agent_status()
            .is_some_and(|s| s.state == "working")));
        session.send_raw(b"\r".to_vec());
        assert!(wait_until(|| session
            .agent_status()
            .is_some_and(|s| s.state == "blocked")));
        assert!(
            wait_until(|| session.take_agent_alert()),
            "a new wait enqueues another alert"
        );
        assert!(!session.take_agent_alert());
        session.disconnect();
        assert!(wait_until(|| !session.is_alive()));
        assert!(
            !session.take_agent_alert(),
            "no stale alert after disconnect"
        );
        session.shutdown();
    }
}

#[cfg(test)]
mod reported_cwd_tests {
    use super::resolve_reported_cwd;

    #[test]
    fn remote_paths_are_accepted_without_a_local_directory_check() {
        // Certainly not a local directory; a remote path must still be usable.
        let remote = "/definitely/not/a/local/dir/metroterm-osc7";
        assert!(!std::path::Path::new(remote).is_dir());
        assert_eq!(
            resolve_reported_cwd(remote, true).as_deref(),
            Some(std::path::Path::new(remote))
        );
        // The same value is rejected for a local session.
        assert!(resolve_reported_cwd(remote, false).is_none());
    }

    #[test]
    fn file_urls_are_unwrapped_and_empty_or_control_values_rejected() {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        if let Some(home) = home.filter(|dir| dir.is_dir()) {
            let url = format!("file://{}/", home.display());
            assert_eq!(
                resolve_reported_cwd(&url, false).as_deref(),
                Some(home.as_path())
            );
            assert_eq!(
                resolve_reported_cwd(&format!("file://localhost{}", home.display()), true)
                    .as_deref(),
                Some(home.as_path())
            );
        }
        assert!(resolve_reported_cwd("", true).is_none());
        assert!(resolve_reported_cwd("file://", true).is_none());
        assert!(resolve_reported_cwd("/tmp/a\u{1}", true).is_none());
    }
}
