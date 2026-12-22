//! SFTP browser state and requests, isolated from local file operations and
//! SSH session generations.
use crate::Panel;
use crate::state::FilesField;
use gpui::Context;
use std::collections::HashSet;
use term_core::SharedSshLease;
use term_core::sftp::{RemoteDirectory, RemoteEntry};
use term_i18n::i18n;

pub struct RemoteFilerState {
    pub(crate) tab_id: Option<String>,
    pub(crate) path: String,
    pub(crate) entries: Vec<RemoteEntry>,
    pub(crate) selected: HashSet<String>,
    pub(crate) anchor: Option<String>,
    pub(crate) pending: Option<RemotePending>,
    pub(crate) error: Option<String>,
    pub(crate) loading: bool,
    pub(crate) initialized: bool,
    pub(crate) generation: u64,
    pub(crate) lease: Option<SharedSshLease>,
    pub(crate) sort: usize,
    pub(crate) ascending: bool,
}

impl Default for RemoteFilerState {
    fn default() -> Self {
        Self {
            tab_id: None,
            path: String::new(),
            entries: Vec::new(),
            selected: HashSet::new(),
            anchor: None,
            pending: None,
            error: None,
            loading: false,
            initialized: false,
            generation: 0,
            lease: None,
            sort: 0,
            ascending: true,
        }
    }
}

impl RemoteFilerState {
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    #[must_use]
    pub fn selected(&self) -> &HashSet<String> {
        &self.selected
    }

    #[must_use]
    pub fn entries(&self) -> &[RemoteEntry] {
        &self.entries
    }

    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    #[must_use]
    pub fn loading(&self) -> bool {
        self.loading
    }

    #[must_use]
    pub fn lease(&self) -> Option<&SharedSshLease> {
        self.lease.as_ref()
    }

    pub fn select_visible(&mut self, visible: &[String], name: &str, control: bool, shift: bool) {
        self.select(visible, name, control, shift);
    }

    pub(crate) fn select(&mut self, visible: &[String], name: &str, control: bool, shift: bool) {
        let Some(target) = visible.iter().position(|item| item == name) else {
            return;
        };
        if shift {
            let anchor = self
                .anchor
                .as_ref()
                .and_then(|a| visible.iter().position(|item| item == a))
                .unwrap_or(target);
            if !control {
                self.selected.clear();
            }
            self.selected.extend(
                visible[anchor.min(target)..=anchor.max(target)]
                    .iter()
                    .cloned(),
            );
            self.anchor = Some(visible[anchor].clone());
        } else if control {
            if !self.selected.remove(name) {
                self.selected.insert(name.to_string());
                self.anchor = Some(name.to_string());
            } else if self.anchor.as_deref() == Some(name) {
                self.anchor = None;
            }
        } else {
            self.selected.clear();
            self.selected.insert(name.to_string());
            self.anchor = Some(name.to_string());
        }
    }

    pub fn invalidate(&mut self) {
        self.tab_id = None;
        self.path.clear();
        self.entries.clear();
        self.selected.clear();
        self.anchor = None;
        self.pending = None;
        self.error = None;
        self.loading = false;
        self.initialized = false;
        self.lease = None;
        self.generation = self.generation.wrapping_add(1);
    }
}

/// Confirmation state for a pending remote batch operation.
pub struct RemotePending {
    pub tab_id: String,
    pub directory: String,
    pub items: Vec<RemoteEntry>,
    pub lease: SharedSshLease,
}

pub fn filter_and_sort(
    entries: &mut Vec<RemoteEntry>,
    show_hidden: bool,
    query: &str,
    sort: usize,
    ascending: bool,
) {
    let query = query.to_lowercase();
    entries.retain(|e| {
        (show_hidden || !e.name.starts_with('.')) && e.name.to_lowercase().contains(&query)
    });
    entries.sort_by(|a, b| {
        let dir = b.directory.cmp(&a.directory);
        let order = match sort {
            1 => a.modified.cmp(&b.modified),
            2 => (a.directory, a.symlink).cmp(&(b.directory, b.symlink)),
            3 => a.size.cmp(&b.size),
            4 => a.mode.cmp(&b.mode),
            5 => a.uid.cmp(&b.uid),
            6 => a.gid.cmp(&b.gid),
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        };
        dir.then(if ascending { order } else { order.reverse() })
            .then(a.name.cmp(&b.name))
    });
}

impl Panel {
    pub(crate) fn remote_visible_entries(&self, cx: &gpui::App) -> Vec<RemoteEntry> {
        let source = self.host.source(cx);
        let current = self.state.remote.tab_id.as_deref() == source.tab_id.as_deref()
            && self
                .state
                .remote
                .lease
                .as_ref()
                .is_some_and(SharedSshLease::is_current);
        let mut entries = if current {
            self.state.remote.entries.clone()
        } else {
            Vec::new()
        };
        filter_and_sort(
            &mut entries,
            self.state.filer.show_hidden,
            &self.state.filer.search_query,
            self.state.remote.sort,
            self.state.remote.ascending,
        );
        entries
    }

    pub fn poll_remote_filer(&mut self, cx: &mut Context<Self>) {
        let source = self.host.source(&*cx);
        if !source.is_ssh {
            return;
        }
        let Some(id) = source.tab_id.clone() else {
            return;
        };
        if self.state.remote.tab_id.as_deref() != Some(id.as_str()) {
            self.state.remote.generation = self.state.remote.generation.wrapping_add(1);
            self.state.remote.tab_id = Some(id);
            self.state.remote.entries.clear();
            self.state.remote.selected.clear();
            self.state.remote.anchor = None;
            self.state.remote.path.clear();
            self.state.remote.error = None;
            self.state.remote.lease = None;
            self.state.remote.loading = false;
            self.state.remote.initialized = false;
            self.state.path_draft = ".".into();
            cx.notify();
        }
        let stale = self
            .state
            .remote
            .lease
            .as_ref()
            .is_some_and(|lease| !lease.is_current());
        if !source.session_alive || stale {
            if self.state.remote.initialized
                || self.state.remote.loading
                || !self.state.remote.entries.is_empty()
            {
                self.state.remote.generation = self.state.remote.generation.wrapping_add(1);
                self.state.remote.entries.clear();
                self.state.remote.selected.clear();
                self.state.remote.anchor = None;
                if self.state.remote.pending.take().is_some() {
                    self.state.operation = None;
                    self.active_field = FilesField::None;
                }
                self.state.remote.lease = None;
                self.state.remote.loading = false;
                self.state.remote.initialized = false;
                self.state.remote.error = Some(i18n("SSH session is disconnected.").to_string());
                cx.notify();
            }
        } else if !self.state.remote.initialized
            && !self.state.remote.loading
            && self.host.is_panel_visible(&*cx)
        {
            let path = if self.state.remote.path.is_empty() {
                ".".to_string()
            } else {
                self.state.remote.path.clone()
            };
            self.request_remote_filer(path, cx);
        }
    }

    pub fn request_remote_filer(&mut self, path: String, cx: &mut Context<Self>) {
        let source = self.host.source(&*cx);
        if !source.is_ssh {
            return;
        }
        let Some(id) = source.tab_id.clone() else {
            return;
        };
        if !source.sftp_enabled {
            // Disabled in the profile: never open an SFTP channel. Mark the
            // browser initialized so the poll stops retrying.
            self.state.remote.error = Some(i18n("SFTP is disabled for this session.").to_string());
            self.state.remote.loading = false;
            self.state.remote.initialized = true;
            cx.notify();
            return;
        }
        let Some(lease) = source.ssh_lease.clone() else {
            self.state.remote.error = Some(i18n("SSH session is disconnected.").to_string());
            self.state.remote.loading = false;
            cx.notify();
            return;
        };
        let guard = lease.clone();
        let state_lease = lease.clone();
        let path = if path.starts_with('/') || path == "." || self.state.remote.path.is_empty() {
            path
        } else {
            format!("{}/{}", self.state.remote.path.trim_end_matches('/'), path)
        };
        self.state.remote.generation = self.state.remote.generation.wrapping_add(1);
        let generation = self.state.remote.generation;
        self.state.remote.tab_id = Some(id.clone());
        self.state.remote.lease = Some(state_lease);
        self.state.remote.loading = true;
        self.state.remote.initialized = true;
        self.state.remote.error = None;
        let result = term_core::sftp::list_directory(lease, path);
        cx.spawn(async move |weak, cx| {
            let result = result
                .recv()
                .await
                .unwrap_or_else(|_| Err("SFTP worker stopped.".into()));
            let _ = weak.update(cx, |panel, cx| {
                let source = panel.host.source(&*cx);
                if source.tab_id.as_deref() != Some(id.as_str())
                    || panel.state.remote.generation != generation
                    || !guard.is_current()
                {
                    return;
                }
                panel.state.remote.loading = false;
                match result {
                    Ok(RemoteDirectory { path, entries }) => {
                        if panel.state.remote.path != path {
                            panel.state.remote.selected.clear();
                            panel.state.remote.anchor = None;
                        } else {
                            panel
                                .state
                                .remote
                                .selected
                                .retain(|name| entries.iter().any(|e| &e.name == name));
                        }
                        panel.state.remote.path = path.clone();
                        panel.state.remote.entries = entries;
                        if panel.active_field != FilesField::Path {
                            panel.state.path_draft = path;
                        }
                    }
                    Err(error) => panel.state.remote.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
