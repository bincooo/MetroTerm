//! SFTP browser isolated from local file operations and SSH session generations.
use super::*;
use gpui::Point;
use metroterm_session::sftp::{RemoteDirectory, RemoteEntry};

pub(in crate::shell) struct RemoteFilerState {
    pub(in crate::shell) tab_id: Option<String>,
    pub(in crate::shell) path: String,
    pub(in crate::shell) entries: Vec<RemoteEntry>,
    pub(in crate::shell) selected: HashSet<String>,
    pub(in crate::shell) anchor: Option<String>,
    pub(in crate::shell) pending: Option<super::remote_batch::RemotePending>,
    error: Option<String>,
    pub(in crate::shell) loading: bool,
    initialized: bool,
    generation: u64,
    pub(in crate::shell) lease: Option<metroterm_session::SharedSshLease>,
    pub(in crate::shell) sort: usize,
    pub(in crate::shell) ascending: bool,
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
    pub(in crate::shell) fn generation(&self) -> u64 {
        self.generation
    }
    /// Selection entry point for the shared Files panel.
    pub(in crate::shell) fn select_visible(
        &mut self,
        visible: &[String],
        name: &str,
        control: bool,
        shift: bool,
    ) {
        self.select(visible, name, control, shift);
    }

    fn select(&mut self, visible: &[String], name: &str, control: bool, shift: bool) {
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
                self.selected.insert(name.to_owned());
                self.anchor = Some(name.to_owned());
            } else if self.anchor.as_deref() == Some(name) {
                self.anchor = None;
            }
        } else {
            self.selected.clear();
            self.selected.insert(name.to_owned());
            self.anchor = Some(name.to_owned());
        }
    }
    pub(in crate::shell) fn invalidate(&mut self) {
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

pub(in crate::shell) fn filter_and_sort(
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

impl Workbench {
    pub(in crate::shell) fn poll_remote_filer(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            return;
        };
        if tab.profile.transport != TransportKind::Ssh {
            return;
        }
        let id = tab.id.clone();
        let session = tab.primary_view.read(cx).session.clone();
        if self.remote_filer.tab_id.as_deref() != Some(id.as_str()) {
            self.remote_filer.generation = self.remote_filer.generation.wrapping_add(1);
            self.remote_filer.tab_id = Some(id);
            self.remote_filer.entries.clear();
            self.remote_filer.selected.clear();
            self.remote_filer.anchor = None;
            self.remote_filer.path.clear();
            self.remote_filer.error = None;
            self.remote_filer.lease = None;
            self.remote_filer.loading = false;
            self.remote_filer.initialized = false;
            self.filer_path_draft = ".".into();
            cx.notify();
        }
        let stale = self
            .remote_filer
            .lease
            .as_ref()
            .is_some_and(|lease| !lease.is_current());
        if !session.is_alive() || stale {
            if self.remote_filer.initialized
                || self.remote_filer.loading
                || !self.remote_filer.entries.is_empty()
            {
                self.remote_filer.generation = self.remote_filer.generation.wrapping_add(1);
                self.remote_filer.entries.clear();
                self.remote_filer.selected.clear();
                self.remote_filer.anchor = None;
                if self.remote_filer.pending.take().is_some() {
                    self.filer_operation = None;
                    self.active_input = ActiveTextInput::None;
                }
                self.remote_filer.lease = None;
                self.remote_filer.loading = false;
                self.remote_filer.initialized = false;
                self.remote_filer.error = Some(tr("SSH session is disconnected.").to_owned());
                cx.notify();
            }
        } else if !self.remote_filer.initialized
            && !self.remote_filer.loading
            && self.is_dock_view_visible(DockPanelView::Filer)
        {
            let path = if self.remote_filer.path.is_empty() {
                ".".to_owned()
            } else {
                self.remote_filer.path.clone()
            };
            self.request_remote_filer(path, cx);
        }
    }

    pub(in crate::shell) fn request_remote_filer(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            return;
        };
        if tab.profile.transport != TransportKind::Ssh {
            return;
        }
        if !tab.profile.sftp_enabled {
            // Disabled in the profile: never open an SFTP channel. Mark the
            // browser initialized so the poll stops retrying.
            self.remote_filer.error = Some(tr("SFTP is disabled for this session.").to_owned());
            self.remote_filer.loading = false;
            self.remote_filer.initialized = true;
            cx.notify();
            return;
        }
        let id = tab.id.clone();
        let session = tab.primary_view.read(cx).session.clone();
        let Some(lease) = session.shared_ssh() else {
            self.remote_filer.error = Some(tr("SSH session is disconnected.").to_owned());
            self.remote_filer.loading = false;
            cx.notify();
            return;
        };
        let guard = lease.clone();
        let state_lease = lease.clone();
        let path = if path.starts_with('/') || path == "." || self.remote_filer.path.is_empty() {
            path
        } else {
            format!("{}/{}", self.remote_filer.path.trim_end_matches('/'), path)
        };
        self.remote_filer.generation = self.remote_filer.generation.wrapping_add(1);
        let generation = self.remote_filer.generation;
        self.remote_filer.tab_id = Some(id.clone());
        self.remote_filer.lease = Some(state_lease);
        self.remote_filer.loading = true;
        self.remote_filer.initialized = true;
        self.remote_filer.error = None;
        let result = metroterm_session::sftp::list_directory(lease, path);
        cx.spawn(async move |weak, cx| {
            let result = result
                .recv()
                .await
                .unwrap_or_else(|_| Err("SFTP worker stopped.".into()));
            let _ = weak.update(cx, |this, cx| {
                if this.current_filer_tab() != Some(id.as_str())
                    || this.remote_filer.generation != generation
                    || !guard.is_current()
                {
                    return;
                }
                this.remote_filer.loading = false;
                match result {
                    Ok(RemoteDirectory { path, entries }) => {
                        if this.remote_filer.path != path {
                            this.remote_filer.selected.clear();
                            this.remote_filer.anchor = None;
                        } else {
                            this.remote_filer
                                .selected
                                .retain(|name| entries.iter().any(|e| &e.name == name));
                        }
                        this.remote_filer.path = path.clone();
                        this.remote_filer.entries = entries;
                        if this.active_input != ActiveTextInput::FilerPath {
                            this.filer_path_draft = path;
                        }
                    }
                    Err(error) => this.remote_filer.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// Zero-sized backend for SFTP tabs.
pub(in crate::shell) struct RemoteFiler;

fn visible_entries(wb: &Workbench) -> Vec<RemoteEntry> {
    let current = wb.remote_filer.tab_id.as_deref() == wb.current_filer_tab()
        && wb
            .remote_filer
            .lease
            .as_ref()
            .is_some_and(|lease| lease.is_current());
    let mut entries = if current {
        wb.remote_filer.entries.clone()
    } else {
        Vec::new()
    };
    filter_and_sort(
        &mut entries,
        wb.filer.show_hidden,
        &wb.filer.search_query,
        wb.remote_filer.sort,
        wb.remote_filer.ascending,
    );
    entries
}

impl FilerSource for RemoteFiler {
    fn path_text(&self, wb: &Workbench) -> String {
        if wb.filer_path_draft.trim().is_empty() {
            if wb.remote_filer.path.is_empty() {
                ".".to_owned()
            } else {
                wb.remote_filer.path.clone()
            }
        } else {
            wb.filer_path_draft.clone()
        }
    }

    fn rows(&self, wb: &Workbench) -> Vec<FilerRow> {
        visible_entries(wb)
            .into_iter()
            .take(250)
            .map(|entry| {
                let is_dir = entry.directory || entry.symlink;
                FilerRow {
                    key: entry.name.clone(),
                    name: entry.name.clone(),
                    is_dir,
                    is_symlink: entry.symlink,
                    is_hidden: entry.name.starts_with('.'),
                    modified_epoch_secs: entry.modified.map_or(0, i64::from),
                    size_bytes: if is_dir { None } else { entry.size },
                    permissions: entry.mode.map_or_else(String::new, |mode| {
                        permissions_from_mode(mode, entry.directory, entry.symlink)
                    }),
                    owner: entry.uid.map_or_else(String::new, |id| id.to_string()),
                    group: entry.gid.map_or_else(String::new, |id| id.to_string()),
                    extension_name: if is_dir {
                        String::new()
                    } else {
                        entry.name.clone()
                    },
                }
            })
            .collect()
    }

    fn selected(&self, wb: &Workbench) -> HashSet<String> {
        wb.remote_filer.selected.clone()
    }

    fn sort(&self, wb: &Workbench) -> (FilerSortBy, bool) {
        let sort = wb.remote_filer.sort;
        (
            FilerSortBy::ALL[sort.min(FilerSortBy::ALL.len() - 1)],
            wb.remote_filer.ascending,
        )
    }

    fn status_note(&self, wb: &Workbench) -> Option<String> {
        if let Some(failure) = wb.remote_transfer.failures.first() {
            return Some(format!(
                "{} {}: {}",
                wb.remote_transfer.failures.len(),
                tr("failed"),
                failure.error
            ));
        }
        let transfer = wb.remote_transfer.active.as_ref()?;
        Some(match transfer.total() {
            Some(total) => format!(
                "{} / {} · {} {}",
                transfer.transferred(),
                total,
                wb.remote_transfer.pending.len(),
                tr("queued")
            ),
            None => format!(
                "{} · {} {}",
                transfer.transferred(),
                wb.remote_transfer.pending.len(),
                tr("queued")
            ),
        })
    }
}

impl FilerBackend for RemoteFiler {
    fn open_dir(&self, wb: &mut Workbench, key: &str, cx: &mut Context<Workbench>) {
        let path = format!("{}/{}", wb.remote_filer.path.trim_end_matches('/'), key);
        wb.request_remote_filer(path, cx);
    }

    fn navigate(&self, wb: &mut Workbench, path: &str, cx: &mut Context<Workbench>) {
        wb.request_remote_filer(path.to_owned(), cx);
    }

    fn up(&self, wb: &mut Workbench, cx: &mut Context<Workbench>) {
        let path = wb.remote_filer.path.trim_end_matches('/');
        let parent = path
            .rsplit_once('/')
            .map_or("/", |(p, _)| if p.is_empty() { "/" } else { p })
            .to_owned();
        wb.request_remote_filer(parent, cx);
    }

    // The remote browser has no history stack.
    fn back(&self, _wb: &mut Workbench) {}

    fn refresh(&self, wb: &mut Workbench, cx: &mut Context<Workbench>) {
        let path = wb.remote_filer.path.clone();
        wb.request_remote_filer(path, cx);
    }

    fn select(&self, wb: &mut Workbench, key: &str, control: bool, shift: bool) {
        let visible: Vec<String> = visible_entries(wb)
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        wb.remote_filer
            .select_visible(&visible, key, control, shift);
    }

    fn cycle_sort(&self, wb: &mut Workbench, column: FilerSortBy) {
        let index = column.col_index();
        if wb.remote_filer.sort == index {
            wb.remote_filer.ascending = !wb.remote_filer.ascending;
        } else {
            wb.remote_filer.sort = index;
            wb.remote_filer.ascending = true;
        }
    }

    fn context(
        &self,
        wb: &mut Workbench,
        key: &str,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        cx.stop_propagation();
        dismiss_metro_tooltips(cx);
        wb.close_popovers();
        let visible: Vec<String> = visible_entries(wb)
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        wb.remote_filer.select_visible(&visible, key, false, false);
        wb.filer_row_context = Some((
            std::path::PathBuf::from(key),
            std::path::PathBuf::from(wb.remote_filer.path.clone()),
            None,
        ));
        wb.filer_row_context_pos = (position.x / px(1.0), position.y / px(1.0));
        wb.active_popover = Some(FloatingPopover::FilerRowContext);
        wb.bump_menu_anim();
        wb.show_workbench_popup(FloatingPopover::FilerRowContext, window, cx);
        wb.active_input = ActiveTextInput::None;
        window.focus(&wb.filer_focus_handle, cx);
        cx.notify();
    }

    fn drop_paths(
        &self,
        wb: &mut Workbench,
        paths: Vec<std::path::PathBuf>,
        cx: &mut Context<Workbench>,
    ) {
        wb.drop_remote_upload(paths, cx);
    }

    fn supports_terminal_follow(&self) -> bool {
        false
    }

    /// The remote shell's cwd is not observable over SFTP, so this is the
    /// server login directory (`.` resolves to it).
    fn terminal_folder(&self, wb: &Workbench, cx: &App) -> Option<String> {
        let _ = (wb, cx);
        Some(".".to_owned())
    }

    /// Remote paths as text; the terminal shell on the other side resolves them.
    fn send_paths(&self, wb: &Workbench) -> Vec<String> {
        let base = wb.remote_filer.path.trim_end_matches('/');
        let mut names: Vec<&String> = wb.remote_filer.selected.iter().collect();
        names.sort();
        if names.is_empty() {
            return vec![if base.is_empty() {
                "/".to_owned()
            } else {
                base.to_owned()
            }];
        }
        names
            .into_iter()
            .map(|name| format!("{base}/{name}"))
            .collect()
    }

    fn accepts_drops(&self) -> bool {
        true
    }

    fn row_menu(&self, wb: &Workbench, target: &std::path::Path) -> Vec<FilerMenuRow> {
        filer_row_menu(
            wb.filer_row_is_dir(target),
            FilerRowMenuCaps {
                selected: !wb.filer_selected_keys().is_empty(),
                can_mutate: true,
                can_rename: true,
                can_create_folder: true,
                can_download: true,
                can_upload: true,
                has_home: true,
            },
        )
    }

    fn row_action(
        &self,
        wb: &mut Workbench,
        action: usize,
        target: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        wb.handle_remote_filer_row_action(action, target, window, cx);
    }
    fn more_rows(&self, wb: &Workbench) -> Vec<FilerMenuRow> {
        let mut rows = filer_more_menu_base(FilerRowMenuCaps {
            selected: !wb.filer_selected_keys().is_empty(),
            can_mutate: true,
            can_rename: true,
            can_create_folder: true,
            can_download: true,
            can_upload: true,
            has_home: true,
        });
        if let Some(row) = rows.iter_mut().find(|row| row.action == 8) {
            row.icon = if wb.filer.show_hidden {
                IconName::Check
            } else {
                IconName::Eye
            };
        }
        rows
    }

    fn more_action(
        &self,
        wb: &mut Workbench,
        action: usize,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        // Exactly the local shell's items; only the transport behind each one
        // differs.
        match action {
            0 => {
                wb.filer.search_open = true;
                wb.active_input = ActiveTextInput::FilerSearch;
                wb.edit_field = ActiveTextInput::None;
                window.focus(&wb.filer_focus_handle, cx);
            }
            1 => wb.begin_filer_operation(FilerOperation::CreateFolder, window, cx),
            2 => wb.begin_filer_operation(FilerOperation::Rename, window, cx),
            3 => wb.begin_remote_batch(FilerOperation::Delete, window, cx),
            4 => wb.begin_remote_batch(FilerOperation::Move, window, cx),
            5 => wb.begin_remote_batch(FilerOperation::Copy, window, cx),
            6 => {
                wb.close_popovers();
                // "." resolves to the server login directory.
                wb.request_remote_filer(".".to_owned(), cx);
            }
            7 => {
                wb.close_popovers();
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                    wb.remote_filer.path.clone(),
                ));
                wb.status_message = tr("Folder path copied").to_owned();
            }
            8 => {
                wb.close_popovers();
                wb.filer.show_hidden = !wb.filer.show_hidden;
            }
            9 => wb.begin_remote_batch(FilerOperation::Permissions, window, cx),
            _ => {}
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn remote_multi_and_range_selection_is_scoped_to_visible_rows() {
        let mut state = RemoteFilerState::default();
        let rows = ["a", "b", "c", "d"].map(str::to_owned);
        state.select(&rows, "b", false, false);
        state.select(&rows, "d", false, true);
        assert_eq!(state.selected.len(), 3);
        assert!(
            state.selected.contains("b")
                && state.selected.contains("c")
                && state.selected.contains("d")
        );
        state.select(&rows, "c", true, false);
        assert!(!state.selected.contains("c"));
        state.invalidate();
        assert!(state.selected.is_empty() && state.anchor.is_none());
    }

    #[test]
    fn remote_search_and_sort_respect_hidden_and_directories() {
        let make = |name: &str, directory, size| RemoteEntry {
            name: name.into(),
            directory,
            symlink: false,
            regular: !directory,
            size: Some(size),
            mode: None,
            modified: None,
            uid: None,
            gid: None,
        };
        let source = vec![
            make("Beta", false, 9),
            make("alpha", false, 3),
            make("Folder", true, 2),
            make(".secret", false, 1),
        ];
        let mut visible = source.clone();
        filter_and_sort(&mut visible, false, "", 0, true);
        assert_eq!(
            visible.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["Folder", "alpha", "Beta"]
        );
        let mut sorted = source.clone();
        filter_and_sort(&mut sorted, true, "", 3, false);
        assert_eq!(
            sorted.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["Folder", "Beta", "alpha", ".secret"]
        );
        let mut searched = source;
        filter_and_sort(&mut searched, true, "SEC", 0, true);
        assert_eq!(searched[0].name, ".secret");
    }

    #[test]
    #[ignore = "requires isolated X11, disposable SSH server, SFTP and agent"]
    fn sftp_gui_isolates_remote_and_local_and_invalidates_on_disconnect() {
        let port: u16 = std::env::var("METROTERM_TEST_SSH_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
        let path = std::env::var("METROTERM_TEST_SFTP_DIR").unwrap();
        let result = crate::shell::gui_tests::run_gui_phases(
            200,
            Duration::from_millis(100),
            crate::actions::register_keybindings,
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(30.0), px(30.0)),
                    size(px(1100.0), px(720.0)),
                ))),
                show: true,
                ..Default::default()
            },
            |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
            (0u32, None::<std::path::PathBuf>, None::<Instant>),
            "timed out waiting for SFTP GUI".to_owned(),
            None,
            move |(phase, local_dir, cancel_started), app, handle| {
                let step = crate::shell::gui_tests::update_workbench(
                    handle,
                    app,
                    |wb, window, cx| -> Result<bool, String> {
                        match *phase {
                            0 => {
                                *local_dir = Some(wb.filer.current_dir.clone());
                                let mut profile = ConnectionProfile::local_default();
                                profile.transport = TransportKind::Ssh;
                                profile.host = "127.0.0.1".into();
                                profile.port = port;
                                profile.username = username.clone();
                                wb.spawn_tab_from_profile(profile, cx);
                                *phase = 1;
                            }
                            1 if wb.ssh_prompt.is_some() => {
                                wb.respond_ssh_prompt(true, window, cx);
                                *phase = 2;
                            }
                            2 if wb
                                .tabs
                                .last()
                                .is_some_and(|t| t.primary_view.read(cx).session.is_alive()) =>
                            {
                                if wb.local_filer_allowed() {
                                    return Err("remote tab exposed local filer".into());
                                }
                                wb.request_remote_filer(path.clone(), cx);
                                *phase = 3;
                            }
                            3 if !wb.remote_filer.loading => {
                                if let Some(error) = &wb.remote_filer.error {
                                    return Err(format!("SFTP error: {error}"));
                                }
                                if wb.remote_filer.path != path
                                    || !wb
                                        .remote_filer
                                        .entries
                                        .iter()
                                        .any(|e| e.name == "remote-file.txt")
                                    || !wb
                                        .remote_filer
                                        .entries
                                        .iter()
                                        .any(|e| e.name == "remote-dir" && e.directory)
                                {
                                    return Err("remote directory entries differ".into());
                                }
                                let visible =
                                    vec!["remote-dir".to_owned(), "remote-file.txt".to_owned()];
                                wb.remote_filer.select(&visible, "remote-dir", false, false);
                                wb.remote_filer
                                    .select(&visible, "remote-file.txt", false, true);
                                if wb.remote_filer.selected.len() != 2 {
                                    return Err("remote range selection failed".into());
                                }
                                wb.request_remote_filer(format!("{path}/remote-dir"), cx);
                                *phase = 4;
                            }
                            4 if !wb.remote_filer.loading => {
                                if wb.remote_filer.path != format!("{path}/remote-dir") {
                                    return Err("remote directory navigation failed".into());
                                }
                                if !wb.remote_filer.selected.is_empty() {
                                    return Err("selection survived directory change".into());
                                }
                                wb.activate_terminal_tab(0);
                                if !wb.local_filer_allowed()
                                    || Some(&wb.filer.current_dir) != local_dir.as_ref()
                                {
                                    return Err(
                                        "remote browsing changed local filesystem context".into()
                                    );
                                }
                                let last = wb.tabs.len() - 1;
                                wb.activate_terminal_tab(last);
                                std::os::unix::fs::symlink(
                                    "remote-file.txt",
                                    std::path::Path::new(&path).join("remote-link"),
                                )
                                .map_err(|e| e.to_string())?;
                                wb.request_remote_filer(path.clone(), cx);
                                *phase = 5;
                            }
                            5 if !wb.remote_filer.loading => {
                                wb.remote_filer.selected.insert("remote-file.txt".into());
                                wb.remote_filer.selected.insert("remote-link".into());
                                wb.begin_remote_batch(FilerOperation::Copy, window, cx);
                                if !wb.remote_batch_pending() {
                                    return Err("remote batch dialog did not start".into());
                                }
                                wb.filer_operation_text = format!("{path}/remote-dir");
                                wb.submit_filer_operation(cx);
                                *phase = 6;
                            }
                            6 if !wb.filer_batch_in_progress && !wb.remote_filer.loading => {
                                if !std::path::Path::new(&path)
                                    .join("remote-dir/remote-file.txt")
                                    .exists()
                                {
                                    return Err(format!(
                                        "remote copy failed: {}",
                                        wb.status_message
                                    ));
                                }
                                if std::fs::read_link(
                                    std::path::Path::new(&path).join("remote-dir/remote-link"),
                                )
                                .map_err(|e| e.to_string())?
                                    != std::path::Path::new("remote-file.txt")
                                {
                                    return Err("GUI symbolic link copy failed".into());
                                }
                                wb.remote_filer.selected.insert("remote-file.txt".into());
                                wb.begin_remote_batch(FilerOperation::Permissions, window, cx);
                                wb.filer_operation_text = "640".into();
                                wb.submit_filer_operation(cx);
                                *phase = 8;
                            }
                            8 if !wb.filer_batch_in_progress && !wb.remote_filer.loading => {
                                use std::os::unix::fs::PermissionsExt;
                                let mode = std::fs::metadata(
                                    std::path::Path::new(&path).join("remote-file.txt"),
                                )
                                .map_err(|e| e.to_string())?
                                .permissions()
                                .mode()
                                    & 0o777;
                                if mode != 0o640 {
                                    return Err(format!(
                                        "remote permissions failed: {}",
                                        wb.status_message
                                    ));
                                }
                                // Move the copy back into the parent under its own name after removing the original.
                                wb.remote_filer.selected.insert("remote-file.txt".into());
                                wb.begin_remote_batch(FilerOperation::Delete, window, cx);
                                if !std::path::Path::new(&path).join("remote-file.txt").exists() {
                                    return Err("remote file deleted before confirmation".into());
                                }
                                wb.submit_filer_operation(cx);
                                *phase = 7;
                            }
                            7 if !wb.filer_batch_in_progress && !wb.remote_filer.loading => {
                                if std::path::Path::new(&path).join("remote-file.txt").exists()
                                    || !std::path::Path::new(&path)
                                        .join("remote-dir/remote-file.txt")
                                        .exists()
                                {
                                    return Err(format!(
                                        "remote deletion failed: {}",
                                        wb.status_message
                                    ));
                                }
                                wb.request_remote_filer(format!("{path}/remote-dir"), cx);
                                *phase = 9;
                            }
                            9 if !wb.remote_filer.loading => {
                                wb.remote_filer.selected.insert("remote-file.txt".into());
                                wb.begin_remote_batch(FilerOperation::Move, window, cx);
                                wb.filer_operation_text = path.clone();
                                wb.submit_filer_operation(cx);
                                *phase = 10;
                            }
                            10 if !wb.filer_batch_in_progress && !wb.remote_filer.loading => {
                                if !std::path::Path::new(&path).join("remote-file.txt").exists()
                                    || std::path::Path::new(&path)
                                        .join("remote-dir/remote-file.txt")
                                        .exists()
                                {
                                    return Err(format!(
                                        "remote move failed: {}",
                                        wb.status_message
                                    ));
                                }
                                let local = std::path::Path::new(&path).join("local-upload");
                                std::fs::write(&local, b"gui upload").map_err(|e| e.to_string())?;
                                std::fs::create_dir(
                                    std::path::Path::new(&path).join("download-dir"),
                                )
                                .map_err(|e| e.to_string())?;
                                let tab = wb.tabs.last().unwrap();
                                let id = tab.id.clone();
                                let lease = tab
                                    .primary_view
                                    .read(cx)
                                    .session
                                    .shared_ssh()
                                    .ok_or("missing transfer lease")?;
                                let remote_dir = format!("{path}/remote-dir");
                                wb.start_remote_transfer(
                                    id,
                                    remote_dir.clone(),
                                    lease,
                                    metroterm_session::sftp::transfer::TransferRequest::Upload {
                                        local_file: local,
                                        remote_directory: remote_dir,
                                    },
                                    cx,
                                );
                                *phase = 11;
                            }
                            11 if wb.remote_transfer.active.is_none()
                                && !wb.remote_filer.loading =>
                            {
                                let uploaded =
                                    std::path::Path::new(&path).join("remote-dir/local-upload");
                                if std::fs::read(&uploaded).map_err(|e| e.to_string())?
                                    != b"gui upload"
                                {
                                    return Err("GUI upload failed".into());
                                }
                                let entry = wb
                                    .remote_filer
                                    .entries
                                    .iter()
                                    .find(|entry| entry.name == "local-upload")
                                    .cloned()
                                    .ok_or("uploaded file absent from listing")?;
                                let tab = wb.tabs.last().unwrap();
                                let id = tab.id.clone();
                                let lease = tab
                                    .primary_view
                                    .read(cx)
                                    .session
                                    .shared_ssh()
                                    .ok_or("missing transfer lease")?;
                                let remote_dir = format!("{path}/remote-dir");
                                wb.start_remote_transfer(
                                    id,
                                    remote_dir.clone(),
                                    lease,
                                    metroterm_session::sftp::transfer::TransferRequest::Download {
                                        remote_directory: remote_dir,
                                        remote_file: entry,
                                        local_directory: std::path::Path::new(&path)
                                            .join("download-dir"),
                                    },
                                    cx,
                                );
                                *phase = 12;
                            }
                            12 if wb.remote_transfer.active.is_none()
                                && !wb.remote_filer.loading =>
                            {
                                if std::fs::read(
                                    std::path::Path::new(&path).join("download-dir/local-upload"),
                                )
                                .map_err(|e| e.to_string())?
                                    != b"gui upload"
                                {
                                    return Err("GUI download failed".into());
                                }
                                let root = std::path::Path::new(&path);
                                std::fs::write(root.join("queued-a"), b"A")
                                    .map_err(|e| e.to_string())?;
                                std::fs::write(root.join("queued-b"), b"B")
                                    .map_err(|e| e.to_string())?;
                                std::fs::write(root.join("remote-dir/queued-b"), b"original")
                                    .map_err(|e| e.to_string())?;
                                let tab = wb.tabs.last().unwrap();
                                let id = tab.id.clone();
                                let lease = tab
                                    .primary_view
                                    .read(cx)
                                    .session
                                    .shared_ssh()
                                    .ok_or("missing queue lease")?;
                                let remote_dir = format!("{path}/remote-dir");
                                let requests = ["queued-a", "queued-b"]
                                    .into_iter()
                                    .map(|name| {
                                        metroterm_session::sftp::transfer::TransferRequest::Upload {
                                            local_file: root.join(name),
                                            remote_directory: remote_dir.clone(),
                                        }
                                    })
                                    .collect();
                                wb.enqueue_remote_transfers(id, remote_dir, lease, requests, cx);
                                if wb.remote_transfer.pending.len() != 1 {
                                    return Err("queue did not retain second request".into());
                                }
                                *phase = 13;
                            }
                            13 if wb.remote_transfer.active.is_none()
                                && wb.remote_transfer.pending.is_empty()
                                && !wb.remote_filer.loading =>
                            {
                                let root = std::path::Path::new(&path);
                                if std::fs::read(root.join("remote-dir/queued-a"))
                                    .map_err(|e| e.to_string())?
                                    != b"A"
                                    || std::fs::read(root.join("remote-dir/queued-b"))
                                        .map_err(|e| e.to_string())?
                                        != b"original"
                                    || wb.remote_transfer.failures.len() != 1
                                {
                                    return Err(format!(
                                        "queue conflict handling failed: {}",
                                        wb.status_message
                                    ));
                                }
                                std::fs::remove_file(root.join("remote-dir/queued-b"))
                                    .map_err(|e| e.to_string())?;
                                wb.retry_remote_transfer(0, cx);
                                *phase = 14;
                            }
                            14 if wb.remote_transfer.active.is_none()
                                && wb.remote_transfer.pending.is_empty()
                                && !wb.remote_filer.loading =>
                            {
                                let root = std::path::Path::new(&path);
                                if !wb.remote_transfer.failures.is_empty()
                                    || std::fs::read(root.join("remote-dir/queued-b"))
                                        .map_err(|e| e.to_string())?
                                        != b"B"
                                {
                                    return Err(format!(
                                        "manual retry failed: {}",
                                        wb.status_message
                                    ));
                                }
                                let slow = std::fs::File::create(root.join("slow"))
                                    .map_err(|e| e.to_string())?;
                                slow.set_len(65 * 1024 * 1024).map_err(|e| e.to_string())?;
                                std::fs::write(root.join("never-started"), b"no")
                                    .map_err(|e| e.to_string())?;
                                let tab = wb.tabs.last().unwrap();
                                let id = tab.id.clone();
                                let lease = tab
                                    .primary_view
                                    .read(cx)
                                    .session
                                    .shared_ssh()
                                    .ok_or("missing queue lease")?;
                                let remote_dir = format!("{path}/remote-dir");
                                let requests = ["slow", "never-started"]
                                    .into_iter()
                                    .map(|name| {
                                        metroterm_session::sftp::transfer::TransferRequest::Upload {
                                            local_file: root.join(name),
                                            remote_directory: remote_dir.clone(),
                                        }
                                    })
                                    .collect();
                                wb.enqueue_remote_transfers(id, remote_dir, lease, requests, cx);
                                if wb.remote_transfer.pending.len() != 1 {
                                    return Err("cancel test did not queue".into());
                                }
                                wb.cancel_remote_transfer();
                                *phase = 15;
                            }
                            15 if wb.remote_transfer.active.is_none()
                                && !wb.remote_filer.loading =>
                            {
                                if !wb.remote_transfer.pending.is_empty()
                                    || std::path::Path::new(&path)
                                        .join("remote-dir/never-started")
                                        .exists()
                                {
                                    return Err("cancelled queued item started".into());
                                }
                                let root = std::path::Path::new(&path);
                                std::fs::create_dir(root.join("gui-tree"))
                                    .map_err(|e| e.to_string())?;
                                std::fs::create_dir(root.join("gui-tree/nested"))
                                    .map_err(|e| e.to_string())?;
                                std::fs::write(root.join("gui-tree/nested/payload"), b"tree")
                                    .map_err(|e| e.to_string())?;
                                let tab = wb.tabs.last().unwrap();
                                let id = tab.id.clone();
                                let lease = tab
                                    .primary_view
                                    .read(cx)
                                    .session
                                    .shared_ssh()
                                    .ok_or("missing tree lease")?;
                                let remote_dir = format!("{path}/remote-dir");
                                wb.start_remote_transfer(id, remote_dir.clone(), lease,
                                    metroterm_session::sftp::transfer::TransferRequest::UploadDirectory { local_directory: root.join("gui-tree"), remote_directory: remote_dir }, cx);
                                *phase = 16;
                            }
                            16 if wb.remote_transfer.active.is_none()
                                && !wb.remote_filer.loading =>
                            {
                                let root = std::path::Path::new(&path);
                                if std::fs::read(root.join("remote-dir/gui-tree/nested/payload"))
                                    .map_err(|e| e.to_string())?
                                    != b"tree"
                                {
                                    return Err(format!(
                                        "GUI tree upload failed: {}",
                                        wb.status_message
                                    ));
                                }
                                let entry = wb
                                    .remote_filer
                                    .entries
                                    .iter()
                                    .find(|e| e.name == "gui-tree")
                                    .cloned()
                                    .ok_or("tree absent in listing")?;
                                let tab = wb.tabs.last().unwrap();
                                let id = tab.id.clone();
                                let lease = tab
                                    .primary_view
                                    .read(cx)
                                    .session
                                    .shared_ssh()
                                    .ok_or("missing tree lease")?;
                                let remote_dir = format!("{path}/remote-dir");
                                wb.start_remote_transfer(id, remote_dir.clone(), lease,
                                    metroterm_session::sftp::transfer::TransferRequest::DownloadDirectory { remote_directory: remote_dir, remote_entry: entry, local_directory: root.join("download-dir") }, cx);
                                *phase = 17;
                            }
                            17 if wb.remote_transfer.active.is_none()
                                && !wb.remote_filer.loading =>
                            {
                                if std::fs::read(
                                    std::path::Path::new(&path)
                                        .join("download-dir/gui-tree/nested/payload"),
                                )
                                .map_err(|e| e.to_string())?
                                    != b"tree"
                                {
                                    return Err(format!(
                                        "GUI tree download failed: {}",
                                        wb.status_message
                                    ));
                                }
                                std::fs::write(
                                    std::path::Path::new(&path).join("drag-upload"),
                                    b"dragged",
                                )
                                .map_err(|e| e.to_string())?;
                                *phase = 18;
                            }
                            19 if std::path::Path::new(&path)
                                .join("remote-dir/drag-upload")
                                .exists()
                                && wb.remote_transfer.active.is_none()
                                && !wb.remote_filer.loading =>
                            {
                                if std::fs::read(
                                    std::path::Path::new(&path).join("remote-dir/drag-upload"),
                                )
                                .map_err(|e| e.to_string())?
                                    != b"dragged"
                                {
                                    return Err("file drop content mismatch".into());
                                }
                                let dir = std::path::Path::new(&path).join("drag-dir");
                                std::fs::create_dir(&dir).map_err(|e| e.to_string())?;
                                std::fs::write(dir.join("child"), b"dragged directory")
                                    .map_err(|e| e.to_string())?;
                                *phase = 21;
                            }
                            22 if std::path::Path::new(&path)
                                .join("remote-dir/drag-dir/child")
                                .exists()
                                && wb.remote_transfer.active.is_none()
                                && !wb.remote_filer.loading =>
                            {
                                if std::fs::read(
                                    std::path::Path::new(&path).join("remote-dir/drag-dir/child"),
                                )
                                .map_err(|e| e.to_string())?
                                    != b"dragged directory"
                                {
                                    return Err("directory drop content mismatch".into());
                                }
                                let local = std::path::Path::new(&path).join("cancel-dropped");
                                std::fs::write(&local, b"must not enqueue")
                                    .map_err(|e| e.to_string())?;
                                wb.drop_remote_upload(vec![local], cx);
                                wb.cancel_remote_transfer();
                                *cancel_started = Some(std::time::Instant::now());
                                *phase = 20;
                            }
                            20 if cancel_started
                                .is_some_and(|t| t.elapsed() >= Duration::from_millis(700)) =>
                            {
                                if std::path::Path::new(&path)
                                    .join("remote-dir/cancel-dropped")
                                    .exists()
                                    || wb.remote_transfer.active.is_some()
                                    || !wb.remote_transfer.pending.is_empty()
                                {
                                    return Err("cancelled drop was enqueued".into());
                                }
                                wb.tabs
                                    .last()
                                    .unwrap()
                                    .primary_view
                                    .read(cx)
                                    .session
                                    .disconnect();
                                wb.poll_remote_filer(cx);
                                if !wb.remote_filer.entries.is_empty()
                                    || wb.remote_filer.lease.is_some()
                                {
                                    return Err("remote data survived disconnect".into());
                                }
                                for tab in &wb.tabs {
                                    tab.primary_view.read(cx).session.shutdown();
                                }
                                return Ok(true);
                            }
                            _ => {}
                        }
                        Ok(false)
                    },
                );
                if *phase == 18 || *phase == 21 {
                    use gpui::{AppContext as _, InputEvent as _};
                    let local = std::path::Path::new(&path).join(if *phase == 18 {
                        "drag-upload"
                    } else {
                        "drag-dir"
                    });
                    let drag = gpui::ExternalPaths([local].into_iter().collect());
                    let dispatched = app.update_window(*handle, |_, window, cx| {
                        window.draw(cx).clear(cx);
                        let position = point(px(100.0), px(575.0));
                        window.dispatch_event(
                            gpui::FileDropEvent::Entered {
                                position,
                                paths: drag,
                            }
                            .to_platform_input(),
                            cx,
                        );
                        window.dispatch_event(
                            gpui::FileDropEvent::Submit { position }.to_platform_input(),
                            cx,
                        );
                    });
                    if let Err(error) = dispatched {
                        return Err(error.to_string());
                    }
                    *phase = if *phase == 18 { 19 } else { 22 };
                }
                step
            },
            None,
        );
        result.expect("SFTP GUI test failed");
    }
}

impl Workbench {
    /// SFTP actions for the shared row menu.
    pub(in crate::shell) fn handle_remote_filer_row_action(
        &mut self,
        action: usize,
        target: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = target.to_string_lossy().into_owned();
        let row_path = format!("{}/{}", self.remote_filer.path.trim_end_matches('/'), name);
        // Same item order as the shared row menu.
        match action {
            0 => {
                if self.filer_row_is_dir(target) {
                    self.request_remote_filer(row_path, cx);
                }
            }
            1 => self.begin_filer_operation(FilerOperation::Rename, window, cx),
            6 => self.begin_filer_operation(FilerOperation::CreateFolder, window, cx),
            2 => self.begin_remote_batch(FilerOperation::Delete, window, cx),
            3 => self.begin_remote_batch(FilerOperation::Move, window, cx),
            4 => self.begin_remote_batch(FilerOperation::Copy, window, cx),
            5 => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(row_path));
                self.status_message = tr("Path copied").to_owned();
            }
            7 => self.choose_remote_transfer(true, false, cx),
            8 => {
                self.close_popovers();
                // "." resolves to the server login directory.
                self.request_remote_filer(".".to_owned(), cx);
            }
            9 => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                    self.remote_filer.path.clone(),
                ));
                self.status_message = tr("Folder path copied").to_owned();
            }
            10 => {
                let directory = self.remote_filer.path.clone();
                self.request_remote_filer(directory, cx);
            }
            11 => {
                // Copy the selected remote entries to a local folder.
                let visible: Vec<String> = visible_entries(self)
                    .into_iter()
                    .map(|entry| entry.name)
                    .collect();
                self.remote_filer
                    .select_visible(&visible, &name, false, false);
                self.choose_remote_transfer(false, false, cx);
            }
            _ => {}
        }
    }
}

impl Workbench {
    /// SFTP rename / new-folder submitted from the shared file-operation dialog.
    pub(in crate::shell) fn submit_remote_single_operation(
        &mut self,
        op: FilerOperation,
        cx: &mut Context<Self>,
    ) {
        let input = self.filer_operation_text.trim().to_owned();
        let directory = self.remote_filer.path.clone();
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            return;
        };
        let Some(lease) = tab.primary_view.read(cx).session.shared_ssh() else {
            self.status_message = tr("SSH session is disconnected.").to_owned();
            cx.notify();
            return;
        };
        let tab_id = tab.id.clone();
        let invalid =
            input.is_empty() || input.contains('/') || input.chars().any(char::is_control);
        if invalid {
            self.status_message = format!(
                "{}: {}",
                tr("File operation failed"),
                tr(if op == FilerOperation::Rename {
                    "Enter a valid name."
                } else {
                    "Enter a valid folder name."
                })
            );
            cx.notify();
            return;
        }
        let receiver = match op {
            FilerOperation::CreateFolder => {
                metroterm_session::sftp::create_folder(lease, directory.clone(), input)
            }
            FilerOperation::Rename => {
                let from = self
                    .remote_filer
                    .selected
                    .iter()
                    .next()
                    .cloned()
                    .unwrap_or_default();
                if from.is_empty() {
                    self.status_message = tr("Select a file first.").to_owned();
                    cx.notify();
                    return;
                }
                metroterm_session::sftp::rename_entry(lease, directory.clone(), from, input)
            }
            _ => return,
        };
        self.filer_operation = None;
        self.filer_operation_text.clear();
        self.active_input = ActiveTextInput::None;
        self.filer_batch_in_progress = true;
        self.status_message = tr("File batch in progress...").to_owned();
        cx.spawn(async move |weak, cx| {
            let outcome = receiver
                .recv()
                .await
                .unwrap_or_else(|_| Err("SFTP worker stopped.".into()));
            let _ = weak.update(cx, |this, cx| {
                this.filer_batch_in_progress = false;
                this.status_message = match outcome {
                    Ok(()) => tr("File operation completed").to_owned(),
                    Err(error) => format!("{}: {error}", tr("File operation failed")),
                };
                if this.current_filer_tab() == Some(tab_id.as_str())
                    && this.remote_filer.path == directory
                {
                    this.remote_filer.selected.clear();
                    this.remote_filer.anchor = None;
                    this.request_remote_filer(directory, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
