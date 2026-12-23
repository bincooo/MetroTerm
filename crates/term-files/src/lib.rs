//! Files panel crate: file domain model, local/remote browsing and operations,
//! SFTP transfer queue, GPUI component and host contract.
//!
//! The panel entity owns the directory listings, selections, operations,
//! remote listings, transfer queue and transient UI state. Application services
//! (theme, active terminal tabs, status, popovers, dock visibility, clipboard,
//! terminal input) are reached through the minimal [`Host`] trait.

mod actions;
pub mod domain;
mod input;
mod local_batch;
mod local_copy;
mod picker;
mod remote;
mod remote_batch;
mod remote_transfer;
mod rename;
mod state;
mod transfer;
mod view;
mod windows_mode;

pub use domain::{
    DEFAULT_FILER_COLUMN_WIDTHS, FILER_COLUMN_GAP_PX, FileKind, FileSnapshot, FilerEntry,
    FilerError, FilerSortBy, FilerState, LocalFilerOperationLease, MIN_FILER_COLUMN_WIDTHS,
    TerminalCwdTracker, classify_file_name, format_bytes, modified_label_from_epoch,
    permissions_from_mode,
};
pub use local_batch::BatchAction;
pub use local_copy::copy_filer_entry_checked;
pub use picker::{choose_directory_with_zenity, choose_upload_with_zenity};
pub use remote::{RemoteFilerState, filter_and_sort};
pub use rename::rename_without_overwrite;
pub use state::{
    ColumnResizeDrag, FilerOperation, FilesField, FilesPopup, ScrollAxis, ScrollbarDrag, State,
};
pub use transfer::{RemoteTransferState, TransferItem};
pub use view::{
    FILER_MENU_WIDTH, FilerAction, FilerMenuRow, FilerRow, FilerRowMenuCaps, PanelFocus,
    filer_column_label, filer_context_row, filer_menu_row, filer_more_menu_base, filer_row_menu,
    localized_filer_type, quote_filer_paths,
};

use gpui::{App, Context, FocusHandle, Focusable, ScrollHandle, Window};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use term_core::SharedSshLease;
use term_panel_api::PanelState;
use term_theme::MetroTheme;

/// Snapshot of the active terminal that the Files panel can operate on.
#[derive(Clone, Default)]
pub struct FilesSource {
    pub workspace: usize,
    pub tab_id: Option<String>,
    pub is_ssh: bool,
    pub sftp_enabled: bool,
    /// SSH profile with the SFTP browser enabled.
    pub remote: bool,
    /// The active tab is a local terminal that permits local file access.
    pub tab_permits_local: bool,
    pub session_alive: bool,
    pub ssh_lease: Option<SharedSshLease>,
    /// Active terminal shell is cmd/PowerShell on Windows (path quoting).
    pub windows_target: bool,
}

/// Minimal host contract the application implements for the Files panel.
pub trait Host {
    fn theme(&self, cx: &App) -> MetroTheme;
    fn is_locked(&self, cx: &App) -> bool;
    fn source(&self, cx: &App) -> FilesSource;
    fn is_panel_visible(&self, cx: &App) -> bool;
    fn active_terminal_cwd(&self, cx: &App) -> Option<(String, PathBuf)>;
    fn active_terminal_identity(&self, cx: &App) -> Option<(String, String)>;
    fn reveal_panel(&self, window: &mut Window, cx: &mut App);
    fn focus_active_terminal(&self, window: &mut Window, cx: &mut App);
    fn set_status(&self, cx: &mut App, message: String);
    fn status_message(&self, cx: &App) -> String;
    fn open_path(&self, path: &Path, cx: &mut App) -> Result<(), String>;
    fn write_clipboard(&self, cx: &mut App, text: String);
    fn send_to_terminal(&self, text: String, cx: &mut App) -> bool;
    fn popup_open(&self, popup: FilesPopup, cx: &App) -> bool;
    fn open_popup(&self, popup: FilesPopup, window: &mut Window, cx: &mut App);
    fn close_popovers(&self, cx: &mut App);
    fn close_filer_popovers(&self, cx: &mut App);
    fn has_open_popover(&self, cx: &App) -> bool;
    fn dismiss_tooltips(&self, cx: &mut App);
}

/// Standalone Files panel component. Owned by the application as a GPUI entity.
pub struct Panel {
    pub(crate) state: State,
    pub(crate) host: Rc<dyn Host>,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) scroll_v: ScrollHandle,
    pub(crate) scroll_h: ScrollHandle,
    pub(crate) active_field: FilesField,
    pub(crate) edit_anchor: usize,
    pub(crate) edit_cursor: usize,
    pub(crate) edit_dragging: bool,
    pub(crate) ime_marked: Option<Range<usize>>,
    /// Shared caret blink phase, advanced by the single global 530ms tick.
    pub(crate) caret_blink: term_ui::CaretBlink,
    pub(crate) text_viewports:
        std::cell::RefCell<std::collections::HashMap<FilesField, term_ui::TextViewport>>,
}

impl Panel {
    #[must_use]
    pub fn new(host: Rc<dyn Host>, cx: &mut Context<Self>) -> Self {
        Self {
            state: State::new(),
            host,
            focus_handle: cx.focus_handle(),
            scroll_v: ScrollHandle::new(),
            scroll_h: ScrollHandle::new(),
            active_field: FilesField::None,
            edit_anchor: 0,
            edit_cursor: 0,
            edit_dragging: false,
            ime_marked: None,
            caret_blink: term_ui::CaretBlink::new(),
            text_viewports: std::cell::RefCell::new(std::collections::HashMap::new()),
        }
    }

    #[must_use]
    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut State {
        &mut self.state
    }

    #[must_use]
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    #[must_use]
    pub fn scroll_handle(&self) -> ScrollHandle {
        self.scroll_v.clone()
    }

    #[must_use]
    pub fn snapshot(&self) -> PanelState {
        self.state.snapshot()
    }

    pub fn restore(&mut self, state: &PanelState) {
        self.state.restore(state);
        self.active_field = FilesField::None;
        self.edit_anchor = 0;
        self.edit_cursor = 0;
        self.edit_dragging = false;
        self.ime_marked = None;
        self.caret_blink.reset();
        self.text_viewports.borrow_mut().clear();
    }

    #[must_use]
    pub fn active_field(&self) -> FilesField {
        self.active_field
    }

    /// An activity event (focus, click, typing, IME, programmatic rewrite):
    /// show the caret and restart the blink phase.
    pub(crate) fn reset_caret(&mut self) {
        self.caret_blink.reset();
    }

    /// One global-tick step; flips the blink phase only while an input field
    /// is active, so an idle panel never toggles. Called from the single
    /// 530ms tick in the application shell, never from a private timer.
    pub fn tick_caret(&mut self, cx: &mut Context<Self>) {
        if self.active_field != FilesField::None {
            self.caret_blink.tick();
            cx.notify();
        }
    }

    /// Whether the caret of `field` should be painted: focused field, active
    /// window, collapsed selection and a visible blink phase. Render-time
    /// focus facts are the source of truth, so stale active-field flags can
    /// never keep a caret on screen.
    #[must_use]
    pub fn caret_paintable(
        &self,
        field: FilesField,
        focused: bool,
        window_active: bool,
        selection: Option<(usize, usize)>,
    ) -> bool {
        term_ui::caret_visible(
            self.active_field == field && focused,
            window_active,
            selection,
            self.caret_blink.visible(),
        )
    }

    /// Selection highlight shows only while `field` is focused in an active
    /// window; the anchor/cursor data itself is always kept.
    #[must_use]
    pub fn visible_selection(
        field_focused: bool,
        window_active: bool,
        selection: Option<(usize, usize)>,
    ) -> Option<(usize, usize)> {
        (field_focused && window_active)
            .then_some(selection)
            .flatten()
    }

    /// Drop stale input focus after the panel loses focus. Text and selection
    /// data stay intact so refocusing restores them.
    pub fn clear_stale_field(&mut self) -> bool {
        if self.active_field == FilesField::None {
            return false;
        }
        self.active_field = FilesField::None;
        true
    }

    /// Synchronize the panel with the active terminal after tab creation,
    /// switching, closing or moving a tab across workspaces.
    pub fn on_tab_changed(&mut self, cx: &mut Context<Self>) {
        let source = self.host.source(&*cx);
        if self
            .state
            .apply_source_change(source.workspace, source.tab_id.as_deref())
        {
            self.host.close_filer_popovers(&mut *cx);
            self.active_field = FilesField::None;
            self.edit_anchor = 0;
            self.edit_cursor = 0;
            self.ime_marked = None;
            cx.notify();
        }
    }

    pub fn on_workspace_changed(&mut self, cx: &mut Context<Self>) {
        self.on_tab_changed(cx);
    }

    /// Periodic tick: follow the active terminal directory and poll SFTP.
    pub fn poll(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        let source = self.host.source(&*cx);
        if !self.state.filer.remote_mode && source.tab_permits_local {
            if let Some((id, cwd)) = self.host.active_terminal_cwd(&*cx) {
                if self.state.terminal_cwds.observe(
                    id,
                    cwd.clone(),
                    self.state.filer.follow_terminal,
                ) && cwd != self.state.filer.current_dir
                {
                    self.state.filer.navigate_to(cwd);
                    self.state.path_draft = self.state.filer.current_dir.display().to_string();
                    changed = true;
                }
            }
        }
        self.poll_remote_filer(cx);
        if changed {
            cx.notify();
        }
        changed
    }

    #[must_use]
    pub fn local_filer_allowed(&self, cx: &App) -> bool {
        !self.state.filer.remote_mode && self.host.source(cx).tab_permits_local
    }

    #[must_use]
    pub fn filer_is_remote(&self, cx: &App) -> bool {
        self.host.source(cx).remote
    }

    /// Close an open file operation dialog (used when the workspace locks).
    pub fn dismiss_operation(&mut self, cx: &mut Context<Self>) {
        self.state.operation = None;
        cx.notify();
    }

    /// Forget a closed tab's last observed terminal directory.
    pub fn forget_terminal_cwd(&mut self, tab_id: &str) {
        self.state.terminal_cwds.remove(tab_id);
    }

    /// Whether an operation confirmation dialog is currently open.
    #[must_use]
    pub fn operation_open(&self) -> bool {
        self.state.operation.is_some()
    }

    /// Whether a remote batch confirmation is pending.
    #[must_use]
    pub fn remote_batch_pending(&self) -> bool {
        self.state.remote.pending.is_some()
    }
}

impl Focusable for Panel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests;
