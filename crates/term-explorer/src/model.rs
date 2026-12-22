//! Explorer connection tree model: folders, profiles, counts, moves and picker rows.
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use term_core::ConnectionProfile;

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

/// Check the same explicit path or PATH-resolved program that a new PTY would launch.
/// No commands are executed during initialization; availability can change later.
pub(crate) fn local_shell_available(shell: &str, path: &std::ffi::OsStr) -> bool {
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
pub(crate) fn initial_local_profiles(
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
        let Some(folder) = self.folders.iter_mut().find(|f| f.id == source) else {
            return false;
        };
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
        let Some(profile) = self.profiles.iter_mut().find(|p| p.id == source) else {
            return false;
        };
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
        let candidate = format!("{name} (copy)");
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
            .map(|n| format!("{name} (copy {n})"))
            .find(|n| !occupied(n))
            .unwrap_or_else(|| format!("{name} (copy)"))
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::thread;
    use std::time::Duration;
    use term_core::{TerminalSessionHandle, TransportKind};
    use term_theme::TerminalScheme;
    use term_vt::TerminalGridSize;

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
}
