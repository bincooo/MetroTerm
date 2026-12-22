//! Files panel state: domain state, remote listings, operations and transient UI state.
use crate::remote::RemoteFilerState;
use crate::transfer::RemoteTransferState;
use gpui::{Bounds, Pixels};
use serde::Deserialize;
use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use term_panel_api::{PANEL_STATE_PERSISTED, PANEL_STATE_WORKSPACE, PanelState};

use crate::domain::{FileSnapshot, FilerState, LocalFilerOperationLease, TerminalCwdTracker};

/// Active file operation dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilerOperation {
    CreateFolder,
    Rename,
    Delete,
    Move,
    Copy,
    Permissions,
}

/// Editable field inside the Files panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FilesField {
    None,
    Path,
    Search,
    Operation,
}

/// Files-panel popovers hosted by the application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilesPopup {
    More,
    RowContext,
    BlankContext,
}

/// In-progress column width drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnResizeDrag {
    pub col_idx: usize,
    pub start_x: f32,
    pub start_width: f32,
}

/// Scrollbar axis owned by the Files panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollAxis {
    Vertical,
    Horizontal,
}

/// In-progress scrollbar thumb drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarDrag {
    pub axis: ScrollAxis,
    pub start_mouse: f32,
    pub start_offset: f32,
    pub travel: f32,
}

/// Files panel state. Owned by the [`crate::Panel`] entity.
pub struct State {
    pub filer: FilerState,
    pub path_draft: String,
    pub terminal_cwds: TerminalCwdTracker,
    pub remote: RemoteFilerState,
    pub remote_transfer: RemoteTransferState,
    pub operation: Option<FilerOperation>,
    pub operation_owner: Option<LocalFilerOperationLease>,
    pub operation_paths: Vec<PathBuf>,
    pub operation_snapshots: Vec<FileSnapshot>,
    pub operation_directory: Option<PathBuf>,
    pub operation_text: String,
    pub batch_in_progress: bool,
    pub row_context: Option<(PathBuf, PathBuf, Option<LocalFilerOperationLease>)>,
    pub row_context_pos: (f32, f32),
    pub blank_context_pos: (f32, f32),
    pub more_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub hovered_resizer: Option<usize>,
    pub column_drag: Option<ColumnResizeDrag>,
    pub scrollbar_hover: Option<ScrollAxis>,
    pub scrollbar_drag: Option<ScrollbarDrag>,
    pub context_tab: Option<String>,
    pub context_workspace: Option<usize>,
}

impl State {
    #[must_use]
    pub fn new() -> Self {
        let filer = FilerState::default();
        let path_draft = filer.current_dir.display().to_string();
        Self {
            filer,
            path_draft,
            terminal_cwds: TerminalCwdTracker::default(),
            remote: RemoteFilerState::default(),
            remote_transfer: RemoteTransferState::default(),
            operation: None,
            operation_owner: None,
            operation_paths: Vec::new(),
            operation_snapshots: Vec::new(),
            operation_directory: None,
            operation_text: String::new(),
            batch_in_progress: false,
            row_context: None,
            row_context_pos: (0.0, 0.0),
            blank_context_pos: (0.0, 0.0),
            more_bounds: Rc::new(Cell::new(None)),
            hovered_resizer: None,
            column_drag: None,
            scrollbar_hover: None,
            scrollbar_drag: None,
            context_tab: None,
            context_workspace: None,
        }
    }

    /// Cancel an in-progress file operation dialog and remote batch confirmation.
    pub fn cancel_operation(&mut self) {
        self.operation = None;
        self.operation_owner = None;
        self.operation_paths.clear();
        self.operation_snapshots.clear();
        self.operation_directory = None;
        self.operation_text.clear();
        self.remote.pending = None;
    }

    /// Clear state tied to the previous active terminal when the active
    /// tab/workspace changed. Returns whether the context changed.
    pub fn apply_source_change(&mut self, workspace: usize, tab_id: Option<&str>) -> bool {
        if self.context_tab.as_deref() == tab_id && self.context_workspace == Some(workspace) {
            return false;
        }
        self.context_tab = tab_id.map(str::to_owned);
        self.context_workspace = Some(workspace);
        self.remote.invalidate();
        self.operation = None;
        self.operation_owner = None;
        self.operation_paths.clear();
        self.operation_snapshots.clear();
        self.operation_directory = None;
        self.operation_text.clear();
        self.row_context = None;
        self.hovered_resizer = None;
        self.column_drag = None;
        self.filer.search_open = false;
        self.filer.search_query.clear();
        self.path_draft = self.filer.current_dir.display().to_string();
        if let Some(id) = tab_id {
            self.terminal_cwds.remove(id);
        }
        true
    }

    /// Non-destructive snapshot: workspace-scoped state plus the persisted
    /// `filer_follow_terminal` field.
    #[must_use]
    pub fn snapshot(&self) -> PanelState {
        let mut selected_paths: Vec<PathBuf> = self.filer.selected_paths.iter().cloned().collect();
        selected_paths.sort();
        PanelState::from_fragments(
            Some(serde_json::json!({
                "current_dir": self.filer.current_dir,
                "history": self.filer.history,
                "show_hidden": self.filer.show_hidden,
                "sort_by": self.filer.sort_by,
                "sort_ascending": self.filer.sort_ascending,
                "column_widths": self.filer.column_widths,
                "search_open": self.filer.search_open,
                "search_query": self.filer.search_query,
                "selected_path": self.filer.selected_path,
                "selected_paths": selected_paths,
                "selection_anchor": self.filer.selection_anchor,
                "path_draft": self.path_draft,
                "terminal_cwds": self.terminal_cwds,
            })),
            Some(serde_json::json!({
                "filer_follow_terminal": self.filer.follow_terminal,
            })),
            None,
        )
    }

    /// Restore workspace and/or persisted fragments. `Null` resets only the
    /// workspace-scoped state.
    pub fn restore(&mut self, state: &PanelState) {
        if state.is_null() {
            self.reset_workspace();
            return;
        }
        if let Some(persisted) = state.fragment(PANEL_STATE_PERSISTED) {
            match serde_json::from_value::<PersistedFragment>(persisted.clone()) {
                Ok(fragment) => {
                    if let Some(follow) = fragment.filer_follow_terminal {
                        self.filer.follow_terminal = follow;
                    }
                }
                Err(err) => {
                    log::warn!("could not read persisted file panel state: {err}");
                }
            }
        }
        if let Some(workspace) = state.fragment(PANEL_STATE_WORKSPACE) {
            match serde_json::from_value::<WorkspaceFragment>(workspace.clone()) {
                Ok(fragment) => self.apply_workspace_fragment(fragment),
                Err(err) => {
                    log::warn!("could not read workspace file panel state: {err}");
                    self.reset_workspace();
                }
            }
        }
    }

    fn apply_workspace_fragment(&mut self, fragment: WorkspaceFragment) {
        if let Some(dir) = fragment.current_dir {
            self.filer.current_dir = dir;
        }
        self.filer.history = fragment.history;
        self.filer.show_hidden = fragment.show_hidden;
        self.filer.sort_by = fragment.sort_by;
        self.filer.sort_ascending = fragment.sort_ascending;
        if let Some(widths) = fragment.column_widths {
            for (slot, width) in self.filer.column_widths.iter_mut().zip(widths) {
                if width.is_finite() && width > 0.0 {
                    *slot = width;
                }
            }
        }
        self.filer.search_open = fragment.search_open;
        self.filer.search_query = fragment.search_query;
        self.filer.selected_path = fragment.selected_path;
        self.filer.selected_paths = fragment.selected_paths.into_iter().collect::<HashSet<_>>();
        self.filer.selection_anchor = fragment.selection_anchor;
        self.path_draft = fragment
            .path_draft
            .filter(|draft| !draft.trim().is_empty())
            .unwrap_or_else(|| self.filer.current_dir.display().to_string());
        self.terminal_cwds = fragment.terminal_cwds;
        let _ = self.filer.refresh();
        self.filer.reconcile_selection_after_restore();
        self.remote.invalidate();
        self.operation = None;
        self.operation_owner = None;
        self.operation_paths.clear();
        self.operation_snapshots.clear();
        self.operation_directory = None;
        self.operation_text.clear();
        self.row_context = None;
        self.column_drag = None;
    }

    fn reset_workspace(&mut self) {
        self.filer = FilerState::default();
        self.path_draft = self.filer.current_dir.display().to_string();
        self.terminal_cwds = TerminalCwdTracker::default();
        self.remote.invalidate();
        self.operation = None;
        self.operation_owner = None;
        self.operation_paths.clear();
        self.operation_snapshots.clear();
        self.operation_directory = None;
        self.operation_text.clear();
        self.row_context = None;
        self.column_drag = None;
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct PersistedFragment {
    #[serde(default)]
    filer_follow_terminal: Option<bool>,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
struct WorkspaceFragment {
    #[serde(default)]
    current_dir: Option<PathBuf>,
    #[serde(default)]
    history: Vec<PathBuf>,
    #[serde(default)]
    show_hidden: bool,
    #[serde(default)]
    sort_by: crate::domain::FilerSortBy,
    #[serde(default = "default_true")]
    sort_ascending: bool,
    #[serde(default)]
    column_widths: Option<[f32; 7]>,
    #[serde(default)]
    search_open: bool,
    #[serde(default)]
    search_query: String,
    #[serde(default)]
    selected_path: Option<PathBuf>,
    #[serde(default)]
    selected_paths: Vec<PathBuf>,
    #[serde(default)]
    selection_anchor: Option<PathBuf>,
    #[serde(default)]
    path_draft: Option<String>,
    #[serde(default)]
    terminal_cwds: TerminalCwdTracker,
}
