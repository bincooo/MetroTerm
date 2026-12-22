//! Files panel actions: navigation, local and remote operations, menus and
//! context synchronization.
use crate::Panel;
use crate::local_batch::{self, BatchAction};
use crate::rename::rename_without_overwrite;
use crate::state::{FilerOperation, FilesField, FilesPopup};
use crate::view::{
    FilerAction, FilerMenuRow, FilerRow, FilerRowMenuCaps, filer_more_menu_base, filer_row_menu,
    quote_filer_paths,
};
use gpui::{Context, Pixels, Point, Window, px};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use term_i18n::{i18n, i18n_args};

impl Panel {
    pub(crate) fn nav_tab_id(&self, cx: &gpui::App) -> Option<String> {
        self.host.source(cx).tab_id
    }

    pub(crate) fn local_navigate(&mut self, path: impl Into<PathBuf>) {
        self.state.filer.navigate_to(path);
        self.state.path_draft = self.state.filer.current_dir.display().to_string();
    }

    /// Navigate the local listing to a directory from an application menu.
    pub fn navigate_to(&mut self, path: impl Into<PathBuf>, cx: &mut Context<Self>) {
        self.local_navigate(path);
        cx.notify();
    }

    pub fn open_filer_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.host.close_popovers(&mut *cx);
        if !self.local_filer_allowed(&*cx) {
            self.host.set_status(
                &mut *cx,
                i18n("Switch to a local terminal to access local files.").to_string(),
            );
            cx.notify();
            return;
        }
        self.host.reveal_panel(window, &mut *cx);
        self.state.filer.search_open = true;
        self.active_field = FilesField::Search;
        self.edit_anchor = self.state.filer.search_query.len();
        self.edit_cursor = self.edit_anchor;
        self.ime_marked = None;
        self.caret_on = true;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub fn refresh_filer(&mut self, cx: &mut Context<Self>) {
        if !self.local_filer_allowed(&*cx) {
            return;
        }
        let message = match self.state.filer.refresh() {
            Ok(()) => i18n("Folder refreshed").to_string(),
            Err(err) => i18n_args(
                "Could not refresh folder: {error}",
                &[("error", &err.to_string())],
            ),
        };
        self.host.set_status(&mut *cx, message);
        cx.notify();
    }

    pub fn open_filer_selection(&mut self, cx: &mut Context<Self>) {
        if !self.local_filer_allowed(&*cx) {
            return;
        }
        let Some(path) = self.state.filer.selected_path.clone() else {
            return;
        };
        if path.is_dir() {
            self.local_navigate(path);
        } else if let Err(err) = self.host.open_path(&path, &mut *cx) {
            self.host.set_status(
                &mut *cx,
                i18n_args("Could not open file: {error}", &[("error", &err)]),
            );
        }
        cx.notify();
    }

    /// Local row menu actions (the SFTP menu is handled separately).
    pub fn handle_local_filer_row_action(
        &mut self,
        action: usize,
        target: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = self.state.filer.current_dir.clone();
        let target = target.to_path_buf();
        match action {
            0 => self.open_filer_selection(cx),
            1 => self.begin_filer_operation(FilerOperation::Rename, window, cx),
            2 => self.begin_filer_operation(FilerOperation::Delete, window, cx),
            3 => self.begin_filer_operation(FilerOperation::Move, window, cx),
            4 => self.begin_filer_operation(FilerOperation::Copy, window, cx),
            5 => {
                self.host
                    .write_clipboard(&mut *cx, target.to_string_lossy().into_owned());
                self.host
                    .set_status(&mut *cx, i18n("Path copied").to_string());
            }
            6 => self.begin_filer_operation(FilerOperation::CreateFolder, window, cx),
            // Upload belongs to listings that are not the local filesystem.
            8 => {
                if let Some(home) = std::env::var_os("HOME") {
                    self.local_navigate(home);
                }
            }
            9 => {
                self.host
                    .write_clipboard(&mut *cx, directory.to_string_lossy().into_owned());
                self.host
                    .set_status(&mut *cx, i18n("Folder path copied").to_string());
            }
            10 => self.refresh_filer(cx),
            _ => {}
        }
        cx.notify();
    }

    pub fn begin_filer_operation(
        &mut self,
        op: FilerOperation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.host.dismiss_tooltips(&mut *cx);
        self.host.close_popovers(&mut *cx);
        self.state.remote.pending = None;
        if self.state.batch_in_progress {
            self.host.set_status(
                &mut *cx,
                i18n("A file batch is already in progress.").to_string(),
            );
            cx.notify();
            return;
        }
        if !self.local_filer_allowed(&*cx) {
            // SFTP supports New folder and Rename through the same dialog; the
            // batch verbs (delete/copy/move/permissions) go through
            // `begin_remote_batch` instead.
            if !self.filer_is_remote(&*cx)
                || !matches!(op, FilerOperation::CreateFolder | FilerOperation::Rename)
            {
                self.host.set_status(
                    &mut *cx,
                    i18n("Switch to a local terminal to access local files.").to_string(),
                );
                cx.notify();
                return;
            }
            if op == FilerOperation::Rename && self.state.remote.selected.len() != 1 {
                self.host.set_status(
                    &mut *cx,
                    i18n("This operation supports one item at a time.").to_string(),
                );
                cx.notify();
                return;
            }
            self.state.operation_text = if op == FilerOperation::Rename {
                self.state
                    .remote
                    .selected
                    .iter()
                    .next()
                    .cloned()
                    .unwrap_or_default()
            } else {
                String::new()
            };
            self.state.operation = Some(op);
            self.state.operation_owner = None;
            self.host.set_status(&mut *cx, String::new());
            self.active_field = FilesField::Operation;
            self.edit_anchor = 0;
            self.edit_cursor = self.state.operation_text.len();
            self.ime_marked = None;
            self.caret_on = true;
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        if op == FilerOperation::Rename && self.state.filer.selected_paths.len() > 1 {
            self.host.set_status(
                &mut *cx,
                i18n("This operation supports one item at a time.").to_string(),
            );
            cx.notify();
            return;
        }
        self.state.operation_paths = self.state.filer.selected_paths.iter().cloned().collect();
        self.state.operation_paths.sort();
        self.state.operation_snapshots.clear();
        if matches!(
            op,
            FilerOperation::Delete
                | FilerOperation::Copy
                | FilerOperation::Move
                | FilerOperation::Permissions
        ) {
            let snapshots: Option<Vec<_>> = self
                .state
                .operation_paths
                .iter()
                .map(|path| {
                    self.state
                        .filer
                        .entries
                        .iter()
                        .find(|entry| &entry.path == path)
                        .and_then(|entry| entry.snapshot.clone())
                })
                .collect();
            let Some(snapshots) = snapshots.filter(|values| !values.is_empty()) else {
                self.host.set_status(
                    &mut *cx,
                    i18n("Selection snapshot is unavailable; refresh and retry.").to_string(),
                );
                cx.notify();
                return;
            };
            self.state.operation_snapshots = snapshots;
        }
        self.state.operation_directory = Some(self.state.filer.current_dir.clone());
        self.host.set_status(&mut *cx, String::new());
        self.state.operation_text = if op == FilerOperation::Rename {
            self.state
                .filer
                .selected_path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            String::new()
        };
        self.state.operation = Some(op);
        let local_allowed = self.local_filer_allowed(&*cx);
        let tab_id = self.nav_tab_id(&*cx);
        self.state.operation_owner =
            crate::domain::LocalFilerOperationLease::acquire(local_allowed, tab_id.as_deref());
        self.active_field = if op == FilerOperation::Delete {
            FilesField::None
        } else {
            FilesField::Operation
        };
        self.edit_anchor = 0;
        self.edit_cursor = self.state.operation_text.len();
        self.ime_marked = None;
        self.caret_on = true;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub fn submit_filer_operation(&mut self, cx: &mut Context<Self>) {
        let Some(op) = self.state.operation else {
            return;
        };
        if self.state.remote.pending.is_some() {
            self.submit_remote_batch(cx);
            return;
        }
        if self.filer_is_remote(&*cx) {
            self.submit_remote_single_operation(op, cx);
            return;
        }
        let local_allowed = self.local_filer_allowed(&*cx);
        let tab_id = self.nav_tab_id(&*cx);
        if !self
            .state
            .operation_owner
            .as_ref()
            .is_some_and(|lease| lease.permits(local_allowed, tab_id.as_deref()))
        {
            self.state.operation = None;
            self.state.operation_owner = None;
            self.active_field = FilesField::None;
            self.host.set_status(
                &mut *cx,
                i18n("File operation cancelled because the active terminal changed.").to_string(),
            );
            cx.notify();
            return;
        }
        let input = self.state.operation_text.trim().to_string();
        if self.state.operation_directory.as_ref() != Some(&self.state.filer.current_dir) {
            self.state.operation = None;
            self.state.operation_owner = None;
            self.state.operation_paths.clear();
            self.state.operation_snapshots.clear();
            self.host.set_status(
                &mut *cx,
                i18n("File operation cancelled because the folder changed.").to_string(),
            );
            cx.notify();
            return;
        }
        if matches!(
            op,
            FilerOperation::Delete
                | FilerOperation::Copy
                | FilerOperation::Move
                | FilerOperation::Permissions
        ) {
            let action = match op {
                FilerOperation::Delete => BatchAction::Delete,
                FilerOperation::Copy => BatchAction::Copy,
                FilerOperation::Permissions => {
                    let mode = u32::from_str_radix(&input, 8)
                        .ok()
                        .filter(|value| *value <= 0o777 && !input.is_empty() && input.len() <= 3);
                    let Some(mode) = mode else {
                        self.host.set_status(
                            &mut *cx,
                            format!(
                                "{}: {}",
                                i18n("File operation failed"),
                                i18n("Enter an octal mode from 000 to 777.")
                            ),
                        );
                        cx.notify();
                        return;
                    };
                    BatchAction::Permissions(mode)
                }
                _ => BatchAction::Move,
            };
            let destination = if matches!(action, BatchAction::Delete | BatchAction::Permissions(_))
            {
                None
            } else if input.is_empty() {
                self.host.set_status(
                    &mut *cx,
                    i18n("Enter a destination folder path.").to_string(),
                );
                cx.notify();
                return;
            } else {
                Some(PathBuf::from(&input))
            };
            let directory = self.state.filer.current_dir.clone();
            let paths = std::mem::take(&mut self.state.operation_paths);
            let snapshots = std::mem::take(&mut self.state.operation_snapshots);
            let owner = self.state.operation_owner.take();
            self.state.operation = None;
            self.active_field = FilesField::None;
            self.state.batch_in_progress = true;
            self.host
                .set_status(&mut *cx, i18n("File batch in progress...").to_string());
            let work_directory = directory.clone();
            cx.spawn(async move |weak, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        local_batch::execute_with_snapshots(
                            action,
                            &work_directory,
                            &paths,
                            destination.as_deref(),
                            &snapshots,
                        )
                    })
                    .await;
                let _ = weak.update(cx, |panel, cx| {
                    panel.state.batch_in_progress = false;
                    let source = panel.host.source(&*cx);
                    let local_allowed = !panel.state.filer.remote_mode && source.tab_permits_local;
                    if owner
                        .as_ref()
                        .is_some_and(|lease| lease.permits(local_allowed, source.tab_id.as_deref()))
                        && panel.state.filer.current_dir == directory
                    {
                        panel.state.filer.clear_selection();
                        let _ = panel.state.filer.refresh();
                    }
                    let message = match result {
                        Ok(n) => format!("{}: {n}", i18n("File operation completed")),
                        Err(err) => format!("{}: {err}", i18n("File operation failed")),
                    };
                    panel.host.set_status(&mut *cx, message);
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
            return;
        }
        let result: Result<(), String> = (|| {
            if self.state.filer.remote_mode {
                return Err(i18n("Remote file operations are unavailable.").to_string());
            }
            if op == FilerOperation::CreateFolder {
                let p = Path::new(&input);
                if input.is_empty()
                    || p.components().count() != 1
                    || !matches!(p.components().next(), Some(std::path::Component::Normal(_)))
                {
                    return Err(i18n("Enter a valid folder name.").to_string());
                }
                return std::fs::create_dir(self.state.filer.current_dir.join(p))
                    .map_err(|e| e.to_string());
            }
            let source = self
                .state
                .filer
                .selected_path
                .clone()
                .ok_or_else(|| i18n("Select a file first.").to_string())?;
            // CreateFolder and Rename are the only operations not dispatched above.
            let p = Path::new(&input);
            if input.is_empty()
                || p.components().count() != 1
                || !matches!(p.components().next(), Some(std::path::Component::Normal(_)))
            {
                return Err(i18n("Enter a valid name.").to_string());
            }
            let dest = source
                .parent()
                .ok_or_else(|| i18n("Invalid source path.").to_string())?
                .join(p);
            rename_without_overwrite(&source, &dest).map_err(|e| e.to_string())
        })();
        match result {
            Ok(()) => {
                self.state.operation = None;
                self.active_field = FilesField::None;
                self.state.filer.clear_selection();
                let _ = self.state.filer.refresh();
                self.host
                    .set_status(&mut *cx, i18n("File operation completed").to_string());
            }
            Err(err) => {
                self.host.set_status(
                    &mut *cx,
                    format!("{}: {err}", i18n("File operation failed")),
                );
            }
        }
        cx.notify();
    }

    pub(crate) fn filer_rows(&self, cx: &gpui::App) -> Vec<FilerRow> {
        if self.filer_is_remote(cx) {
            self.remote_visible_entries(cx)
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
                            crate::domain::permissions_from_mode(
                                mode,
                                entry.directory,
                                entry.symlink,
                            )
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
        } else {
            self.state
                .filer
                .visible_entries()
                .into_iter()
                .take(250)
                .map(|entry| FilerRow {
                    key: entry.path.to_string_lossy().into_owned(),
                    name: entry.name.clone(),
                    is_dir: entry.is_dir_target,
                    is_symlink: entry.kind == crate::domain::FileKind::Symlink,
                    is_hidden: entry.hidden,
                    modified_epoch_secs: entry.modified_epoch_secs,
                    size_bytes: (!entry.is_dir_target).then_some(entry.size_bytes),
                    permissions: entry.permissions.clone(),
                    owner: entry.owner.clone(),
                    group: entry.group.clone(),
                    extension_name: if entry.is_dir_target {
                        String::new()
                    } else {
                        entry.name.clone()
                    },
                })
                .collect()
        }
    }

    pub(crate) fn filer_selected_keys(&self, cx: &gpui::App) -> HashSet<String> {
        if self.filer_is_remote(cx) {
            self.state.remote.selected.clone()
        } else {
            self.state
                .filer
                .selected_paths
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect()
        }
    }

    pub(crate) fn filer_sort(&self, cx: &gpui::App) -> (crate::domain::FilerSortBy, bool) {
        if self.filer_is_remote(cx) {
            let sort = self.state.remote.sort;
            (
                crate::domain::FilerSortBy::ALL
                    [sort.min(crate::domain::FilerSortBy::ALL.len() - 1)],
                self.state.remote.ascending,
            )
        } else {
            (self.state.filer.sort_by, self.state.filer.sort_ascending)
        }
    }

    pub(crate) fn filer_path_text(&self, cx: &gpui::App) -> String {
        if self.filer_is_remote(cx) {
            if self.state.path_draft.trim().is_empty() {
                if self.state.remote.path.is_empty() {
                    ".".into()
                } else {
                    self.state.remote.path.clone()
                }
            } else {
                self.state.path_draft.clone()
            }
        } else {
            self.state.path_draft.clone()
        }
    }

    pub(crate) fn filer_status_note(&self, cx: &gpui::App) -> Option<String> {
        if !self.filer_is_remote(cx) {
            return None;
        }
        if let Some(failure) = self.state.remote_transfer.failures.first() {
            return Some(format!(
                "{} {}: {}",
                self.state.remote_transfer.failures.len(),
                i18n("failed"),
                failure.error
            ));
        }
        let transfer = self.state.remote_transfer.active.as_ref()?;
        Some(match transfer.total() {
            Some(total) => format!(
                "{} / {} · {} {}",
                transfer.transferred(),
                total,
                self.state.remote_transfer.pending.len(),
                i18n("queued")
            ),
            None => format!(
                "{} · {} {}",
                transfer.transferred(),
                self.state.remote_transfer.pending.len(),
                i18n("queued")
            ),
        })
    }

    pub(crate) fn filer_row_is_dir(&self, target: &Path, cx: &gpui::App) -> bool {
        let key = target.to_string_lossy().into_owned();
        if self.filer_is_remote(cx) {
            self.state
                .remote
                .entries
                .iter()
                .find(|entry| entry.name == key)
                .is_some_and(|entry| entry.directory || entry.symlink)
        } else {
            self.state
                .filer
                .entries
                .iter()
                .find(|entry| entry.path == target)
                .is_some_and(|entry| entry.is_dir_target)
        }
    }

    pub(crate) fn filer_row_context_is_valid(
        &self,
        target: &Path,
        directory: &Path,
        lease: Option<&crate::domain::LocalFilerOperationLease>,
        cx: &gpui::App,
    ) -> bool {
        let row_present = self
            .filer_rows(cx)
            .iter()
            .any(|row| row.key == target.to_string_lossy());
        if !row_present {
            return false;
        }
        // Remote listings have no local lease and no local directory.
        if self.filer_is_remote(cx) {
            return true;
        }
        let source = self.host.source(cx);
        let local_allowed = !self.state.filer.remote_mode && source.tab_permits_local;
        lease.is_some_and(|lease| lease.permits(local_allowed, source.tab_id.as_deref()))
            && self.state.filer.current_dir == directory
    }

    pub fn filer_row_context_rows(&self, target: &Path, cx: &gpui::App) -> Vec<FilerMenuRow> {
        if self.filer_is_remote(cx) {
            filer_row_menu(
                self.filer_row_is_dir(target, cx),
                FilerRowMenuCaps {
                    selected: !self.filer_selected_keys(cx).is_empty(),
                    can_mutate: true,
                    can_rename: true,
                    can_create_folder: true,
                    can_download: true,
                    can_upload: true,
                    has_home: true,
                },
            )
        } else {
            let is_dir = self
                .state
                .filer
                .entries
                .iter()
                .find(|entry| entry.path == target)
                .is_some_and(|entry| entry.is_dir_target);
            let local = self.local_filer_allowed(cx);
            filer_row_menu(
                is_dir,
                FilerRowMenuCaps {
                    selected: self.state.filer.selected_path.is_some(),
                    can_mutate: local,
                    can_rename: local,
                    can_create_folder: local,
                    can_download: false,
                    can_upload: false,
                    has_home: std::env::var_os("HOME").is_some(),
                },
            )
        }
    }

    /// Menu rows for the active transport, with the transport flags supplied
    /// by the caller (safe to compute while the host is busy).
    #[must_use]
    pub fn more_menu_rows(
        &self,
        remote: bool,
        local_allowed: bool,
        home_available: bool,
    ) -> Vec<FilerMenuRow> {
        let rows = if remote {
            filer_more_menu_base(FilerRowMenuCaps {
                selected: !self.state.remote.selected.is_empty(),
                can_mutate: true,
                can_rename: true,
                can_create_folder: true,
                can_download: true,
                can_upload: true,
                has_home: true,
            })
        } else {
            filer_more_menu_base(FilerRowMenuCaps {
                selected: self.state.filer.selected_path.is_some(),
                can_mutate: local_allowed,
                can_rename: local_allowed,
                can_create_folder: local_allowed,
                can_download: false,
                can_upload: false,
                has_home: home_available,
            })
        };
        rows.into_iter()
            .map(|mut row| {
                if row.action == 8 {
                    row.icon = if self.state.filer.show_hidden {
                        term_ui::IconName::Check
                    } else {
                        term_ui::IconName::Eye
                    };
                }
                row
            })
            .collect()
    }

    /// Local access decision for a caller-provided "tab permits local" flag.
    #[must_use]
    pub fn local_allowed_for(&self, tab_permits_local: bool) -> bool {
        !self.state.filer.remote_mode && tab_permits_local
    }

    /// Current row context-menu rows with transport flags supplied by the caller.
    #[must_use]
    pub fn current_row_context_menu_rows(
        &self,
        remote: bool,
        local_allowed: bool,
        home_available: bool,
    ) -> Vec<FilerMenuRow> {
        match self.state.row_context.as_ref() {
            Some((target, ..)) => {
                self.row_context_menu_rows(target, remote, local_allowed, home_available)
            }
            None => Vec::new(),
        }
    }

    /// Whether the open row context target is still valid.
    #[must_use]
    pub fn current_row_context_valid(
        &self,
        remote: bool,
        local_allowed: bool,
        tab_id: Option<&str>,
    ) -> bool {
        match self.state.row_context.as_ref() {
            Some((target, directory, lease)) => self.row_context_valid(
                target,
                directory,
                lease.as_ref(),
                remote,
                local_allowed,
                tab_id,
            ),
            None => false,
        }
    }

    #[must_use]
    pub fn operation_overlay_open(&self, local_allowed: bool) -> bool {
        self.state.operation.is_some() && (local_allowed || self.state.remote.pending.is_some())
    }

    #[must_use]
    pub fn more_bounds(&self) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.state.more_bounds.get()
    }

    #[must_use]
    pub fn row_context_pos(&self) -> (f32, f32) {
        self.state.row_context_pos
    }

    #[must_use]
    pub fn blank_context_pos(&self) -> (f32, f32) {
        self.state.blank_context_pos
    }

    /// Row context-menu rows with transport flags supplied by the caller.
    #[must_use]
    pub fn row_context_menu_rows(
        &self,
        target: &Path,
        remote: bool,
        local_allowed: bool,
        home_available: bool,
    ) -> Vec<FilerMenuRow> {
        if remote {
            let key = target.to_string_lossy().into_owned();
            let is_dir = self
                .state
                .remote
                .entries
                .iter()
                .find(|entry| entry.name == key)
                .is_some_and(|entry| entry.directory || entry.symlink);
            filer_row_menu(
                is_dir,
                FilerRowMenuCaps {
                    selected: !self.state.remote.selected.is_empty(),
                    can_mutate: true,
                    can_rename: true,
                    can_create_folder: true,
                    can_download: true,
                    can_upload: true,
                    has_home: true,
                },
            )
        } else {
            let is_dir = self
                .state
                .filer
                .entries
                .iter()
                .find(|entry| entry.path == target)
                .is_some_and(|entry| entry.is_dir_target);
            filer_row_menu(
                is_dir,
                FilerRowMenuCaps {
                    selected: self.state.filer.selected_path.is_some(),
                    can_mutate: local_allowed,
                    can_rename: local_allowed,
                    can_create_folder: local_allowed,
                    can_download: false,
                    can_upload: false,
                    has_home: home_available,
                },
            )
        }
    }

    /// Whether the row context target is still valid with the supplied flags.
    #[must_use]
    pub fn row_context_valid(
        &self,
        target: &Path,
        directory: &Path,
        lease: Option<&crate::domain::LocalFilerOperationLease>,
        remote: bool,
        local_allowed: bool,
        tab_id: Option<&str>,
    ) -> bool {
        let row_present = if remote {
            self.remote_visible_entries_for(target, remote).is_some()
                || self
                    .state
                    .remote
                    .selected
                    .contains(&target.to_string_lossy().into_owned())
        } else {
            self.state
                .filer
                .entries
                .iter()
                .any(|entry| entry.path == target)
        };
        if !row_present {
            return false;
        }
        if remote {
            return true;
        }
        lease.is_some_and(|lease| lease.permits(local_allowed, tab_id))
            && self.state.filer.current_dir == directory
    }

    fn remote_visible_entries_for(&self, target: &Path, remote: bool) -> Option<()> {
        if !remote {
            return None;
        }
        let key = target.to_string_lossy().into_owned();
        self.state
            .remote
            .entries
            .iter()
            .any(|entry| entry.name == key)
            .then_some(())
    }

    pub fn filer_more_menu_rows(&self, cx: &gpui::App) -> Vec<FilerMenuRow> {
        let source = self.host.source(cx);
        let home_available = std::env::var_os("HOME").is_some();
        if source.remote {
            self.more_menu_rows(true, false, home_available)
        } else {
            let local = !self.state.filer.remote_mode && source.tab_permits_local;
            self.more_menu_rows(false, local, home_available)
        }
    }

    pub fn handle_filer_row_context_action(
        &mut self,
        action: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((target, directory, lease)) = self.state.row_context.clone() else {
            return;
        };
        self.host.close_popovers(&mut *cx);
        if !self.filer_row_context_is_valid(&target, &directory, lease.as_ref(), &*cx) {
            return;
        }
        if self.filer_is_remote(&*cx) {
            self.handle_remote_filer_row_action(action, &target, window, cx);
        } else {
            self.handle_local_filer_row_action(action, &target, window, cx);
        }
        cx.notify();
    }

    pub fn handle_filer_more_action(
        &mut self,
        action: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.filer_is_remote(&*cx) {
            self.handle_remote_more_action(action, window, cx);
        } else {
            self.handle_local_more_action(action, window, cx);
        }
        cx.notify();
    }

    fn handle_local_more_action(
        &mut self,
        action: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if action != 0 && !self.local_filer_allowed(&*cx) {
            self.host.close_popovers(&mut *cx);
            return;
        }
        match action {
            0 => self.open_filer_search(window, cx),
            1 => self.begin_filer_operation(FilerOperation::CreateFolder, window, cx),
            2..=5 if self.state.filer.selected_path.is_some() => {
                let op = match action {
                    2 => FilerOperation::Rename,
                    3 => FilerOperation::Delete,
                    4 => FilerOperation::Move,
                    _ => FilerOperation::Copy,
                };
                self.begin_filer_operation(op, window, cx);
            }
            9 if self.state.filer.selected_path.is_some() => {
                self.begin_filer_operation(FilerOperation::Permissions, window, cx)
            }
            6 => {
                self.host.close_popovers(&mut *cx);
                if let Ok(home) = std::env::var("HOME") {
                    self.local_navigate(home);
                }
            }
            7 => {
                self.host.close_popovers(&mut *cx);
                self.host.write_clipboard(
                    &mut *cx,
                    self.state.filer.current_dir.to_string_lossy().into_owned(),
                );
                self.host
                    .set_status(&mut *cx, i18n("Folder path copied").to_string());
            }
            8 => {
                self.host.close_popovers(&mut *cx);
                self.state.filer.toggle_hidden();
            }
            _ => {}
        }
    }

    fn handle_remote_more_action(
        &mut self,
        action: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Exactly the local shell's items; only the transport behind each one
        // differs.
        match action {
            0 => {
                self.state.filer.search_open = true;
                self.active_field = FilesField::Search;
                self.edit_anchor = 0;
                self.edit_cursor = self.state.filer.search_query.len();
                self.ime_marked = None;
                self.caret_on = true;
                window.focus(&self.focus_handle, cx);
            }
            1 => self.begin_filer_operation(FilerOperation::CreateFolder, window, cx),
            2 => self.begin_filer_operation(FilerOperation::Rename, window, cx),
            3 => self.begin_remote_batch(FilerOperation::Delete, window, cx),
            4 => self.begin_remote_batch(FilerOperation::Move, window, cx),
            5 => self.begin_remote_batch(FilerOperation::Copy, window, cx),
            6 => {
                self.host.close_popovers(&mut *cx);
                // "." resolves to the server login directory.
                self.request_remote_filer(".".to_string(), cx);
            }
            7 => {
                self.host.close_popovers(&mut *cx);
                self.host
                    .write_clipboard(&mut *cx, self.state.remote.path.clone());
                self.host
                    .set_status(&mut *cx, i18n("Folder path copied").to_string());
            }
            8 => {
                self.host.close_popovers(&mut *cx);
                self.state.filer.show_hidden = !self.state.filer.show_hidden;
            }
            9 => self.begin_remote_batch(FilerOperation::Permissions, window, cx),
            _ => {}
        }
    }

    /// SFTP actions for the shared row menu.
    pub fn handle_remote_filer_row_action(
        &mut self,
        action: usize,
        target: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = target.to_string_lossy().into_owned();
        let row_path = format!("{}/{}", self.state.remote.path.trim_end_matches('/'), name);
        // Same item order as the shared row menu.
        match action {
            0 => {
                if self.filer_row_is_dir(target, &*cx) {
                    self.request_remote_filer(row_path, cx);
                }
            }
            1 => self.begin_filer_operation(FilerOperation::Rename, window, cx),
            6 => self.begin_filer_operation(FilerOperation::CreateFolder, window, cx),
            2 => self.begin_remote_batch(FilerOperation::Delete, window, cx),
            3 => self.begin_remote_batch(FilerOperation::Move, window, cx),
            4 => self.begin_remote_batch(FilerOperation::Copy, window, cx),
            5 => {
                self.host.write_clipboard(&mut *cx, row_path);
                self.host
                    .set_status(&mut *cx, i18n("Path copied").to_string());
            }
            7 => self.choose_remote_transfer(true, false, cx),
            8 => {
                self.host.close_popovers(&mut *cx);
                // "." resolves to the server login directory.
                self.request_remote_filer(".".to_string(), cx);
            }
            9 => {
                self.host
                    .write_clipboard(&mut *cx, self.state.remote.path.clone());
                self.host
                    .set_status(&mut *cx, i18n("Folder path copied").to_string());
            }
            10 => {
                let directory = self.state.remote.path.clone();
                self.request_remote_filer(directory, cx);
            }
            11 => {
                // Copy the selected remote entries to a local folder.
                let visible: Vec<String> = self
                    .remote_visible_entries(&*cx)
                    .into_iter()
                    .map(|entry| entry.name)
                    .collect();
                self.state
                    .remote
                    .select_visible(&visible, &name, false, false);
                self.choose_remote_transfer(false, false, cx);
            }
            _ => {}
        }
    }

    /// SFTP rename / new-folder submitted from the shared file-operation dialog.
    pub fn submit_remote_single_operation(&mut self, op: FilerOperation, cx: &mut Context<Self>) {
        let input = self.state.operation_text.trim().to_string();
        let directory = self.state.remote.path.clone();
        let source = self.host.source(&*cx);
        let Some(tab_id) = source.tab_id.clone() else {
            return;
        };
        let Some(lease) = source.ssh_lease.clone() else {
            self.host
                .set_status(&mut *cx, i18n("SSH session is disconnected.").to_string());
            cx.notify();
            return;
        };
        let invalid =
            input.is_empty() || input.contains('/') || input.chars().any(char::is_control);
        if invalid {
            self.host.set_status(
                &mut *cx,
                format!(
                    "{}: {}",
                    i18n("File operation failed"),
                    i18n(if op == FilerOperation::Rename {
                        "Enter a valid name."
                    } else {
                        "Enter a valid folder name."
                    })
                ),
            );
            cx.notify();
            return;
        }
        let receiver = match op {
            FilerOperation::CreateFolder => {
                term_core::sftp::create_folder(lease, directory.clone(), input)
            }
            FilerOperation::Rename => {
                let from = self
                    .state
                    .remote
                    .selected
                    .iter()
                    .next()
                    .cloned()
                    .unwrap_or_default();
                if from.is_empty() {
                    self.host
                        .set_status(&mut *cx, i18n("Select a file first.").to_string());
                    cx.notify();
                    return;
                }
                term_core::sftp::rename_entry(lease, directory.clone(), from, input)
            }
            _ => return,
        };
        self.state.operation = None;
        self.state.operation_text.clear();
        self.active_field = FilesField::None;
        self.state.batch_in_progress = true;
        self.host
            .set_status(&mut *cx, i18n("File batch in progress...").to_string());
        cx.spawn(async move |weak, cx| {
            let outcome = receiver
                .recv()
                .await
                .unwrap_or_else(|_| Err("SFTP worker stopped.".into()));
            let _ = weak.update(cx, |panel, cx| {
                panel.state.batch_in_progress = false;
                let message = match outcome {
                    Ok(()) => i18n("File operation completed").to_string(),
                    Err(error) => format!("{}: {error}", i18n("File operation failed")),
                };
                panel.host.set_status(&mut *cx, message);
                let source = panel.host.source(&*cx);
                if source.tab_id.as_deref() == Some(tab_id.as_str())
                    && panel.state.remote.path == directory
                {
                    panel.state.remote.selected.clear();
                    panel.state.remote.anchor = None;
                    panel.request_remote_filer(directory, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Run a Files-panel action. Transport differences are handled here.
    pub fn apply_filer_action(&mut self, action: FilerAction, cx: &mut Context<Self>) {
        let remote = self.filer_is_remote(&*cx);
        match action {
            FilerAction::Open { key, is_dir, .. } => {
                if is_dir {
                    if remote {
                        let path =
                            format!("{}/{}", self.state.remote.path.trim_end_matches('/'), key);
                        self.request_remote_filer(path, cx);
                    } else {
                        self.local_navigate(PathBuf::from(key));
                    }
                }
            }
            FilerAction::Select {
                key,
                control,
                shift,
                ..
            } => {
                if remote {
                    let visible: Vec<String> = self
                        .remote_visible_entries(&*cx)
                        .into_iter()
                        .map(|entry| entry.name)
                        .collect();
                    self.state
                        .remote
                        .select_visible(&visible, &key, control, shift);
                } else {
                    self.state
                        .filer
                        .select_path(Path::new(&key), control, shift);
                }
            }
            // Context menus are opened with the window, in `apply_filer_action_with_window`.
            FilerAction::Context { .. } => {}
            FilerAction::NavigateUp => {
                if remote {
                    let path = self.state.remote.path.trim_end_matches('/');
                    let parent = path
                        .rsplit_once('/')
                        .map_or("/", |(p, _)| if p.is_empty() { "/" } else { p })
                        .to_string();
                    self.request_remote_filer(parent, cx);
                } else {
                    self.state.filer.navigate_up();
                    self.state.path_draft = self.state.filer.current_dir.display().to_string();
                }
            }
            FilerAction::NavigateBack => {
                if !remote {
                    self.state.filer.navigate_back();
                    self.state.path_draft = self.state.filer.current_dir.display().to_string();
                }
            }
            FilerAction::Refresh => {
                if remote {
                    let path = self.state.remote.path.clone();
                    self.request_remote_filer(path, cx);
                } else {
                    let _ = self.state.filer.refresh();
                }
            }
            FilerAction::Sort(column) => {
                if remote {
                    let index = column.col_index();
                    if self.state.remote.sort == index {
                        self.state.remote.ascending = !self.state.remote.ascending;
                    } else {
                        self.state.remote.sort = index;
                        self.state.remote.ascending = true;
                    }
                } else {
                    self.state.filer.cycle_sort(column);
                }
            }
            FilerAction::ResetColumn(column) => self.state.filer.reset_column_width(column),
            FilerAction::OpenSearch => self.state.filer.search_open = true,
            FilerAction::FocusSearch => {
                if self.active_field != FilesField::Search {
                    self.edit_anchor = self.state.filer.search_query.len();
                    self.edit_cursor = self.edit_anchor;
                }
                self.active_field = FilesField::Search;
                self.ime_marked = None;
                self.caret_on = true;
            }
            FilerAction::CloseSearch => {
                self.state.filer.search_open = false;
                self.state.filer.search_query.clear();
                if self.active_field == FilesField::Search {
                    self.active_field = FilesField::None;
                }
            }
            FilerAction::ToggleFollowTerminal => {
                if remote {
                    return;
                }
                self.state.filer.follow_terminal = !self.state.filer.follow_terminal;
                if self.state.filer.follow_terminal {
                    // Turning follow on jumps to the terminal directory now, so
                    // the panel never sits somewhere the terminal is not.
                    if self.local_filer_allowed(&*cx) {
                        if let Some((id, cwd)) = self.host.active_terminal_cwd(&*cx) {
                            self.state.terminal_cwds.baseline(id, cwd.clone());
                            if cwd != self.state.filer.current_dir {
                                self.local_navigate(cwd);
                            }
                        }
                    }
                    self.host
                        .set_status(&mut *cx, i18n("Follow terminal folder: on").to_string());
                } else {
                    self.host
                        .set_status(&mut *cx, i18n("Follow terminal folder: off").to_string());
                }
            }
            // Both actions address the terminal, which exists for every
            // transport; only the path source differs.
            FilerAction::SendSelectedPath => self.filer_send_selected_path(cx),
            FilerAction::GoToTerminalFolder => self.filer_go_to_terminal_folder(cx),
            FilerAction::DropPaths(paths) => {
                if remote {
                    self.drop_remote_upload(paths, cx);
                }
            }
        }
        // Every action can change the listing, the footer summary or the status
        // line, so always repaint; callers otherwise look like no-ops.
        cx.notify();
    }

    /// Actions that need the window (opening the context menu, focusing the
    /// search field).
    pub fn apply_filer_action_with_window(
        &mut self,
        action: FilerAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            FilerAction::OpenSearch => {
                self.state.filer.search_open = true;
                if !self.filer_is_remote(&*cx) {
                    self.open_filer_search(window, cx);
                } else {
                    window.focus(&self.focus_handle, cx);
                    self.apply_filer_action(FilerAction::FocusSearch, cx);
                    cx.notify();
                }
            }
            FilerAction::FocusSearch => {
                window.focus(&self.focus_handle, cx);
                self.apply_filer_action(FilerAction::FocusSearch, cx);
                cx.notify();
            }
            FilerAction::Context { key, position } => {
                self.open_row_context(&key, position, window, cx);
            }
            other => self.apply_filer_action(other, cx),
        }
    }

    fn open_row_context(
        &mut self,
        key: &str,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remote = self.filer_is_remote(&*cx);
        if remote {
            cx.stop_propagation();
            self.host.dismiss_tooltips(&mut *cx);
            self.host.close_popovers(&mut *cx);
            let visible: Vec<String> = self
                .remote_visible_entries(&*cx)
                .into_iter()
                .map(|entry| entry.name)
                .collect();
            self.state
                .remote
                .select_visible(&visible, key, false, false);
            self.state.row_context = Some((
                PathBuf::from(key),
                PathBuf::from(self.state.remote.path.clone()),
                None,
            ));
            self.state.row_context_pos = (position.x / px(1.0), position.y / px(1.0));
            self.host
                .open_popup(FilesPopup::RowContext, window, &mut *cx);
            self.active_field = FilesField::None;
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        if !self.local_filer_allowed(&*cx) {
            return;
        }
        cx.stop_propagation();
        self.host.dismiss_tooltips(&mut *cx);
        self.host.close_popovers(&mut *cx);
        let path = PathBuf::from(key);
        self.state.filer.select_path(&path, false, false);
        let local_allowed = self.local_filer_allowed(&*cx);
        let tab_id = self.nav_tab_id(&*cx);
        let Some(lease) =
            crate::domain::LocalFilerOperationLease::acquire(local_allowed, tab_id.as_deref())
        else {
            return;
        };
        self.state.row_context = Some((path, self.state.filer.current_dir.clone(), Some(lease)));
        self.state.row_context_pos = (position.x / px(1.0), position.y / px(1.0));
        self.host
            .open_popup(FilesPopup::RowContext, window, &mut *cx);
        self.active_field = FilesField::None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Send the selected path(s) (or the current folder) to the active terminal.
    fn filer_send_selected_path(&mut self, cx: &mut Context<Self>) {
        let source = self.host.source(&*cx);
        let targets: Vec<String> = if source.remote {
            let base = self.state.remote.path.trim_end_matches('/');
            let mut names: Vec<&String> = self.state.remote.selected.iter().collect();
            names.sort();
            if names.is_empty() {
                vec![if base.is_empty() {
                    "/".to_string()
                } else {
                    base.to_string()
                }]
            } else {
                names
                    .into_iter()
                    .map(|name| format!("{base}/{name}"))
                    .collect()
            }
        } else {
            let mut selected: Vec<_> = self
                .state
                .filer
                .selected_paths
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect();
            selected.sort();
            if selected.is_empty() {
                vec![self.state.filer.current_dir.to_string_lossy().into_owned()]
            } else {
                selected
            }
        };
        let windows_target = source.windows_target;
        let sent = match quote_filer_paths(&targets, windows_target) {
            Some(text) if source.session_alive => self.host.send_to_terminal(text, &mut *cx),
            _ => false,
        };
        let message = if sent {
            i18n("File path sent to terminal").to_string()
        } else {
            i18n("File paths were not sent").to_string()
        };
        self.host.set_status(&mut *cx, message);
    }

    /// Jump to the terminal's current directory. SSH sessions report it through
    /// OSC 7, so this works for SFTP listings too.
    fn filer_go_to_terminal_folder(&mut self, cx: &mut Context<Self>) {
        let path = if self.filer_is_remote(&*cx) {
            Some(".".to_string())
        } else {
            self.host
                .active_terminal_cwd(&*cx)
                .map(|(_, cwd)| cwd.display().to_string())
        };
        match path {
            Some(path) => {
                if self.filer_is_remote(&*cx) {
                    self.request_remote_filer(path.clone(), cx);
                } else {
                    self.local_navigate(PathBuf::from(&path));
                }
                self.host
                    .set_status(&mut *cx, format!("{}: {}", i18n("Terminal folder"), path));
                // An SFTP jump is asynchronous; a failure arrives as a listing
                // error, which the footer already shows via `status_note`.
            }
            None => {
                self.host.set_status(
                    &mut *cx,
                    i18n("The terminal has not reported its folder yet.").to_string(),
                );
            }
        }
    }

    pub(crate) fn resize_column(&mut self, col_idx: usize, width: f32) {
        self.state.filer.resize_column(col_idx, width);
    }
}
