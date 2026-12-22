//! Explorer panel crate: connection tree model, state, GPUI component and host contract.
//!
//! The panel entity owns the connection tree, filter, selection and inline dialog
//! state. Application services (tabs, dialogs, persistence, popovers, status)
//! are reached through the minimal [`Host`] trait.

mod input;
mod model;
mod view;

pub use model::{ExplorerTree, FolderPickerRow, SessionFolder};
pub use view::{ExplorerDrag, PanelFocus, context_menu_rows};

use gpui::{App, Context, FocusHandle, Focusable, ScrollHandle, Window};
use serde_json::Value;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use term_core::ConnectionProfile;
use term_panel_api::{PANEL_STATE_SETTINGS, PANEL_STATE_WORKSPACE, PanelState};
use term_theme::MetroTheme;

/// Context-menu target inside the Explorer tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExplorerTarget {
    Folder(String),
    Profile(String),
}

/// Inline Explorer dialog (new folder, rename, delete confirmation).
#[derive(Clone, Debug)]
pub enum ExplorerDialog {
    NewFolder(String),
    Rename(ExplorerTarget),
    Delete(ExplorerTarget),
}

/// Active editable field inside the Explorer panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActiveField {
    None,
    Filter,
    DialogName,
}

/// Minimal host contract the application implements for the Explorer panel.
pub trait Host {
    fn theme(&self, cx: &App) -> MetroTheme;
    fn is_locked(&self, cx: &App) -> bool;
    fn active_profile_ids(&self, cx: &App) -> Vec<String>;
    fn spawn_profile(&self, profile: ConnectionProfile, cx: &mut App);
    fn open_new_session_dialog(&self, cx: &mut App);
    fn open_new_session_in_folder(&self, folder_id: Option<String>, local: bool, cx: &mut App);
    fn open_profile_properties(&self, profile: ConnectionProfile, cx: &mut App);
    fn sync_profile_on_open_tabs(
        &self,
        profile: &ConnectionProfile,
        old_name: Option<&str>,
        cx: &mut App,
    );
    fn set_status(&self, cx: &mut App, message: String);
    fn persist(&self, cx: &mut App);
    fn open_context_popup(&self, window: &mut Window, cx: &mut App);
    fn close_popovers(&self, cx: &mut App);
    fn focus_terminal(&self, window: &mut Window, cx: &mut App);
}

/// Explorer panel state. Owned by the [`Panel`] entity.
pub struct State {
    pub tree: ExplorerTree,
    pub filter: String,
    pub recent_profile_ids: Vec<String>,
    pub context_target: Option<ExplorerTarget>,
    pub context_pos: (f32, f32),
    pub name_draft: String,
    pub hovered_profile: Option<String>,
    pub selected_profile: Option<String>,
    pub selected_folder: Option<String>,
    pub dialog: Option<ExplorerDialog>,
    pub dialog_error: String,
}

impl State {
    #[must_use]
    pub fn new() -> Self {
        Self {
            tree: ExplorerTree::default(),
            filter: String::new(),
            recent_profile_ids: Vec::new(),
            context_target: None,
            context_pos: (0.0, 0.0),
            name_draft: String::new(),
            hovered_profile: None,
            selected_profile: None,
            selected_folder: None,
            dialog: None,
            dialog_error: String::new(),
        }
    }

    #[must_use]
    pub fn tree(&self) -> &ExplorerTree {
        &self.tree
    }

    /// Non-destructive snapshot: workspace filter plus global tree settings.
    #[must_use]
    pub fn snapshot(&self) -> PanelState {
        PanelState::from_fragments(
            Some(serde_json::json!({ "filter": self.filter })),
            None,
            Some(serde_json::json!({
                "explorer": self.tree,
                "recent_profile_ids": self.recent_profile_ids,
            })),
        )
    }

    /// Restore workspace and/or settings fragments. `Null` resets only the
    /// workspace-scoped state and keeps global tree settings.
    pub fn restore(&mut self, state: &PanelState) {
        if state.is_null() {
            self.reset_workspace();
            return;
        }
        if let Some(settings) = state
            .fragment(PANEL_STATE_SETTINGS)
            .and_then(Value::as_object)
        {
            if let Some(raw) = settings.get("explorer") {
                match serde_json::from_value::<ExplorerTree>(raw.clone()) {
                    Ok(tree) => self.tree = tree,
                    Err(err) => {
                        log::warn!("could not read saved explorer tree: {err}");
                        self.tree = ExplorerTree::default();
                    }
                }
            }
            if let Some(raw) = settings.get("recent_profile_ids") {
                match serde_json::from_value::<Vec<String>>(raw.clone()) {
                    Ok(ids) => {
                        let mut restored = Vec::new();
                        for id in ids.into_iter().take(64) {
                            if restored.len() >= 6 {
                                break;
                            }
                            if self.tree.profiles.iter().any(|p| p.id == id)
                                && !restored.contains(&id)
                            {
                                restored.push(id);
                            }
                        }
                        self.recent_profile_ids = restored;
                    }
                    Err(err) => {
                        log::warn!("could not read recent profiles: {err}");
                        self.recent_profile_ids.clear();
                    }
                }
            }
        }
        if let Some(workspace) = state
            .fragment(PANEL_STATE_WORKSPACE)
            .and_then(Value::as_object)
        {
            self.filter = workspace
                .get("filter")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            self.reset_transient();
        }
    }

    fn reset_transient(&mut self) {
        self.context_target = None;
        self.context_pos = (0.0, 0.0);
        self.name_draft.clear();
        self.hovered_profile = None;
        self.selected_profile = None;
        self.selected_folder = None;
        self.dialog = None;
    }

    fn reset_workspace(&mut self) {
        self.filter.clear();
        self.reset_transient();
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

/// Standalone Explorer panel component. Owned by the application as a GPUI entity.
pub struct Panel {
    pub(crate) state: State,
    pub(crate) host: Rc<dyn Host>,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) scroll_handle: ScrollHandle,
    pub(crate) active_field: ActiveField,
    pub(crate) edit_anchor: usize,
    pub(crate) edit_cursor: usize,
    pub(crate) edit_dragging: bool,
    pub(crate) ime_marked: Option<Range<usize>>,
    pub(crate) ime_field: ActiveField,
    /// Shared caret blink phase, advanced by the single global 530ms tick.
    pub(crate) caret_blink: term_ui::CaretBlink,
    pub(crate) text_viewport: RefCell<term_ui::TextViewport>,
}

impl Panel {
    #[must_use]
    pub fn new(host: Rc<dyn Host>, cx: &mut Context<Self>) -> Self {
        Self {
            state: State::new(),
            host,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            active_field: ActiveField::None,
            edit_anchor: 0,
            edit_cursor: 0,
            edit_dragging: false,
            ime_marked: None,
            ime_field: ActiveField::None,
            caret_blink: term_ui::CaretBlink::new(),
            text_viewport: RefCell::new(term_ui::TextViewport::default()),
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
        self.scroll_handle.clone()
    }

    #[must_use]
    pub fn snapshot(&self) -> PanelState {
        self.state.snapshot()
    }

    #[must_use]
    pub fn tree(&self) -> &ExplorerTree {
        self.state.tree()
    }

    /// Insert a profile and expand its parent folder.
    pub fn add_profile(&mut self, profile: ConnectionProfile, cx: &mut Context<Self>) {
        let folder_id = profile.folder_id.clone();
        self.state.tree.add_profile(profile);
        if let Some(id) = folder_id
            && let Some(folder) = self.state.tree.folders.iter_mut().find(|f| f.id == id)
        {
            folder.collapsed = false;
        }
        cx.notify();
    }

    /// Replace a profile with the same id in place.
    pub fn replace_profile(&mut self, profile: ConnectionProfile, cx: &mut Context<Self>) {
        if let Some(existing) = self
            .state
            .tree
            .profiles
            .iter_mut()
            .find(|p| p.id == profile.id)
        {
            *existing = profile;
            cx.notify();
        }
    }

    pub fn push_folder(&mut self, folder: SessionFolder, cx: &mut Context<Self>) {
        self.state.tree.folders.push(folder);
        cx.notify();
    }

    pub fn push_profile(&mut self, profile: ConnectionProfile, cx: &mut Context<Self>) {
        self.state.tree.profiles.push(profile);
        cx.notify();
    }

    /// Drop transient inline dialog state, e.g. when the workspace locks.
    pub fn dismiss_dialog(&mut self, cx: &mut Context<Self>) {
        self.state.dialog = None;
        self.state.dialog_error.clear();
        self.active_field = ActiveField::None;
        self.ime_marked = None;
        cx.notify();
    }

    #[must_use]
    pub fn context_target(&self) -> Option<&ExplorerTarget> {
        self.state.context_target.as_ref()
    }

    #[must_use]
    pub fn context_pos(&self) -> (f32, f32) {
        self.state.context_pos
    }

    #[must_use]
    pub fn dialog_open(&self) -> bool {
        self.state.dialog.is_some()
    }

    #[must_use]
    pub fn profile_is_favorite(&self, id: &str) -> bool {
        self.state
            .tree
            .profiles
            .iter()
            .find(|profile| profile.id == id)
            .is_some_and(|profile| profile.favorite)
    }

    #[must_use]
    pub fn has_recent_profiles(&self) -> bool {
        self.state
            .recent_profile_ids
            .iter()
            .any(|id| self.state.tree.profiles.iter().any(|p| &p.id == id))
    }

    /// Resolvable recent profiles in menu order, capped at the six-entry menu.
    #[must_use]
    pub fn recent_profiles(&self) -> Vec<ConnectionProfile> {
        self.state
            .recent_profile_ids
            .iter()
            .filter_map(|id| self.state.tree.profiles.iter().find(|p| &p.id == id))
            .take(6)
            .cloned()
            .collect()
    }

    pub fn clear_recent_profiles(&mut self, cx: &mut Context<Self>) {
        self.state.recent_profile_ids.clear();
        cx.notify();
    }

    /// Record a profile as the most recent session, keeping at most six unique ids.
    pub fn note_opened_profile(&mut self, id: &str, cx: &mut Context<Self>) {
        let recent = &mut self.state.recent_profile_ids;
        recent.retain(|existing| existing != id);
        recent.insert(0, id.to_string());
        recent.truncate(6);
        cx.notify();
    }

    pub fn restore(&mut self, state: &PanelState) {
        self.state.restore(state);
        self.active_field = ActiveField::None;
        self.edit_anchor = 0;
        self.edit_cursor = 0;
        self.edit_dragging = false;
        self.ime_marked = None;
        self.ime_field = ActiveField::None;
        self.caret_blink.reset();
    }

    #[must_use]
    pub fn active_field(&self) -> ActiveField {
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
        if self.active_field != ActiveField::None {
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
        field: ActiveField,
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
        if self.active_field == ActiveField::None {
            return false;
        }
        self.active_field = ActiveField::None;
        true
    }

    /// Focus the filter input and place the caret at the end.
    pub fn activate_filter(&mut self, cx: &mut Context<Self>) {
        self.active_field = ActiveField::Filter;
        self.edit_cursor = self.state.filter.len();
        self.edit_anchor = self.edit_cursor;
        self.ime_marked = None;
        self.reset_caret();
        cx.notify();
    }

    pub fn toggle_profile_favorite(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.host.is_locked(&*cx) {
            return;
        }
        let Some(profile) = self.state.tree.profiles.iter_mut().find(|p| p.id == id) else {
            return;
        };
        profile.favorite = !profile.favorite;
        let profile = profile.clone();
        self.host
            .sync_profile_on_open_tabs(&profile, None, &mut *cx);
        self.host.set_status(
            cx,
            if profile.favorite {
                term_i18n::i18n_args("Added to favorites: {name}", &[("name", &profile.name)])
            } else {
                term_i18n::i18n_args("Removed from favorites: {name}", &[("name", &profile.name)])
            },
        );
        self.host.persist(&mut *cx);
        cx.notify();
    }

    pub(crate) fn open_context(
        &mut self,
        target: ExplorerTarget,
        ev: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.host.close_popovers(&mut *cx);
        self.state.context_target = Some(target);
        self.state.context_pos = (ev.position.x / gpui::px(1.0), ev.position.y / gpui::px(1.0));
        self.host.open_context_popup(window, &mut *cx);
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn begin_dialog(
        &mut self,
        dialog: ExplorerDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.host.close_popovers(&mut *cx);
        self.host.set_status(cx, String::new());
        self.state.name_draft = match &dialog {
            ExplorerDialog::NewFolder(_) => String::new(),
            ExplorerDialog::Rename(ExplorerTarget::Folder(id)) => self
                .state
                .tree
                .folders
                .iter()
                .find(|f| &f.id == id)
                .map(|f| f.name.clone())
                .unwrap_or_default(),
            ExplorerDialog::Rename(ExplorerTarget::Profile(id)) => self
                .state
                .tree
                .profiles
                .iter()
                .find(|p| &p.id == id)
                .map(|p| p.name.clone())
                .unwrap_or_default(),
            ExplorerDialog::Delete(_) => String::new(),
        };
        self.active_field = if matches!(dialog, ExplorerDialog::Delete(_)) {
            ActiveField::None
        } else {
            ActiveField::DialogName
        };
        self.edit_anchor = 0;
        self.edit_cursor = self.state.name_draft.len();
        self.ime_marked = None;
        self.reset_caret();
        self.state.dialog = Some(dialog);
        self.state.dialog_error.clear();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(crate) fn submit_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.state.dialog.clone() else {
            return;
        };
        let name = self.state.name_draft.trim().to_string();
        if !matches!(dialog, ExplorerDialog::Delete(_)) && name.is_empty() {
            self.state.dialog_error = "Name cannot be empty".to_string();
            self.host.set_status(cx, "Name cannot be empty".to_string());
            cx.notify();
            return;
        }
        if name.eq_ignore_ascii_case("Favorites")
            && matches!(
                &dialog,
                ExplorerDialog::NewFolder(_) | ExplorerDialog::Rename(ExplorerTarget::Folder(_))
            )
        {
            let message =
                "Favorites is a system directory and cannot be created or renamed to that name"
                    .to_string();
            self.state.dialog_error = message.clone();
            self.host.set_status(cx, message);
            cx.notify();
            return;
        }
        match dialog {
            ExplorerDialog::NewFolder(parent) => {
                if self.state.tree.folders.iter().any(|f| f.id == parent) {
                    let id = self.state.tree.fresh_id("folder-custom");
                    self.state.tree.folders.push(SessionFolder {
                        id,
                        name,
                        parent_id: Some(parent.clone()),
                        collapsed: true,
                    });
                    if let Some(folder) =
                        self.state.tree.folders.iter_mut().find(|f| f.id == parent)
                    {
                        folder.collapsed = false;
                    }
                    self.host.set_status(cx, "Folder created".to_string());
                }
            }
            ExplorerDialog::Rename(ExplorerTarget::Folder(id)) => {
                if let Some(folder) = self.state.tree.folders.iter_mut().find(|f| f.id == id) {
                    folder.name = name;
                    self.host.set_status(cx, "Folder renamed".to_string());
                }
            }
            ExplorerDialog::Rename(ExplorerTarget::Profile(id)) => {
                if let Some(profile) = self.state.tree.profiles.iter_mut().find(|p| p.id == id) {
                    let old = profile.name.clone();
                    profile.name = name;
                    let profile = profile.clone();
                    self.host
                        .sync_profile_on_open_tabs(&profile, Some(&old), &mut *cx);
                    self.host
                        .set_status(cx, "Session configuration renamed".to_string());
                }
            }
            ExplorerDialog::Delete(ExplorerTarget::Folder(id)) => {
                self.state.tree.delete_folder_subtree(&id);
                self.host.set_status(
                    cx,
                    "Folder and its session configurations deleted (running terminals are unaffected)"
                        .to_string(),
                );
            }
            ExplorerDialog::Delete(ExplorerTarget::Profile(id)) => {
                self.state.tree.profiles.retain(|p| p.id != id);
                self.host.set_status(
                    cx,
                    "Session configuration deleted (running terminals are unaffected)".to_string(),
                );
            }
        }
        self.state.dialog = None;
        self.state.dialog_error.clear();
        self.active_field = ActiveField::None;
        self.ime_marked = None;
        self.host.persist(&mut *cx);
        self.host.focus_terminal(window, &mut *cx);
        cx.notify();
    }

    pub(crate) fn cancel_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.dialog = None;
        self.state.dialog_error.clear();
        self.active_field = ActiveField::None;
        self.ime_marked = None;
        self.host.focus_terminal(window, &mut *cx);
        cx.notify();
    }

    /// Handle an Explorer context-menu action.
    pub fn handle_menu_action(
        &mut self,
        target: ExplorerTarget,
        action: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.host.close_popovers(&mut *cx);
        if self.host.is_locked(&*cx) {
            return;
        }
        match (target, action) {
            (ExplorerTarget::Folder(id), 0) => {
                let local = self
                    .state
                    .tree
                    .folder_chain(Some(&id))
                    .iter()
                    .any(|name| name == "Local");
                self.host
                    .open_new_session_in_folder(Some(id), local, &mut *cx);
            }
            (ExplorerTarget::Folder(id), 1) => {
                self.begin_dialog(ExplorerDialog::NewFolder(id), window, cx)
            }
            (ExplorerTarget::Folder(id), 2) => {
                if self.state.tree.duplicate_folder(&id).is_some() {
                    self.host
                        .set_status(cx, "Folder and its contents copied".to_string());
                    self.host.persist(&mut *cx);
                }
            }
            (target @ ExplorerTarget::Folder(_), 3) | (target @ ExplorerTarget::Profile(_), 3) => {
                self.begin_dialog(ExplorerDialog::Rename(target), window, cx)
            }
            (target @ ExplorerTarget::Folder(_), 4) | (target @ ExplorerTarget::Profile(_), 4) => {
                self.begin_dialog(ExplorerDialog::Delete(target), window, cx)
            }
            (ExplorerTarget::Profile(id), 0) => {
                if let Some(profile) = self
                    .state
                    .tree
                    .profiles
                    .iter()
                    .find(|p| p.id == id)
                    .cloned()
                {
                    let missing = profile.transport == term_core::TransportKind::Local
                        && profile.shell.as_ref().is_some_and(|s| {
                            s.starts_with('/') && !std::path::Path::new(s).exists()
                        });
                    if missing {
                        self.host
                            .set_status(cx, "Shell path does not exist".to_string());
                    } else {
                        self.host.spawn_profile(profile, &mut *cx);
                        self.host.focus_terminal(window, &mut *cx);
                    }
                }
            }
            (ExplorerTarget::Profile(id), 1) => self.toggle_profile_favorite(&id, cx),
            (ExplorerTarget::Profile(id), 2) => {
                if self.state.tree.duplicate_profile(&id).is_some() {
                    self.host
                        .set_status(cx, "Session configuration copied".to_string());
                    self.host.persist(&mut *cx);
                }
            }
            (ExplorerTarget::Profile(id), 5) => {
                if let Some(profile) = self
                    .state
                    .tree
                    .profiles
                    .iter()
                    .find(|p| p.id == id)
                    .cloned()
                {
                    self.host.open_profile_properties(profile, &mut *cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }
}

impl Focusable for Panel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use term_core::TransportKind;

    #[derive(Default)]
    struct FakeHost {
        statuses: RefCell<Vec<String>>,
        persisted: RefCell<u32>,
    }

    impl Host for FakeHost {
        fn theme(&self, _cx: &App) -> MetroTheme {
            MetroTheme::for_mode(term_theme::MetroThemeMode::Dark)
        }
        fn is_locked(&self, _cx: &App) -> bool {
            false
        }
        fn active_profile_ids(&self, _cx: &App) -> Vec<String> {
            Vec::new()
        }
        fn spawn_profile(&self, _profile: ConnectionProfile, _cx: &mut App) {}
        fn open_new_session_dialog(&self, _cx: &mut App) {}
        fn open_new_session_in_folder(
            &self,
            _folder_id: Option<String>,
            _local: bool,
            _cx: &mut App,
        ) {
        }
        fn open_profile_properties(&self, _profile: ConnectionProfile, _cx: &mut App) {}
        fn sync_profile_on_open_tabs(
            &self,
            _profile: &ConnectionProfile,
            _old_name: Option<&str>,
            _cx: &mut App,
        ) {
        }
        fn set_status(&self, _cx: &mut App, message: String) {
            self.statuses.borrow_mut().push(message);
        }
        fn persist(&self, _cx: &mut App) {
            *self.persisted.borrow_mut() += 1;
        }
        fn open_context_popup(&self, _window: &mut Window, _cx: &mut App) {}
        fn close_popovers(&self, _cx: &mut App) {}
        fn focus_terminal(&self, _window: &mut Window, _cx: &mut App) {}
    }

    fn sample_profile(id: &str, name: &str) -> ConnectionProfile {
        let mut profile = ConnectionProfile::local_default();
        profile.id = id.into();
        profile.name = name.into();
        profile.transport = TransportKind::Ssh;
        profile
    }

    #[test]
    fn snapshot_uses_existing_explorer_and_recent_fields() {
        let mut state = State::new();
        state.filter = "gateway".into();
        state.tree.profiles.push(sample_profile("p1", "Gateway"));
        state.recent_profile_ids = vec!["p1".into()];
        let value = serde_json::to_value(state.snapshot()).unwrap();
        assert_eq!(value["workspace"]["filter"], serde_json::json!("gateway"));
        assert!(value["settings"]["explorer"]["profiles"].is_array());
        assert_eq!(
            value["settings"]["recent_profile_ids"],
            serde_json::json!(["p1"])
        );
    }

    #[test]
    fn restore_filters_recent_ids_and_falls_back_on_malformed_tree() {
        let mut state = State::new();
        let snapshot = PanelState::from_fragments(
            Some(serde_json::json!({ "filter": "ssh" })),
            None,
            Some(serde_json::json!({
                "explorer": ExplorerTree::default(),
                "recent_profile_ids": ["missing", "conn-local-shell", "conn-local-shell", "a", "b", "c", "d", "e"],
            })),
        );
        state.restore(&snapshot);
        assert_eq!(state.filter, "ssh");
        assert_eq!(state.recent_profile_ids.len(), 1);
        assert_eq!(state.recent_profile_ids[0], "conn-local-shell");

        let malformed = PanelState::from_fragments(
            None,
            None,
            Some(serde_json::json!({ "explorer": "not-a-tree" })),
        );
        state.restore(&malformed);
        assert!(!state.tree.folders.is_empty());
    }

    #[test]
    fn null_state_resets_only_workspace_filter() {
        let mut state = State::new();
        state.tree.profiles.push(sample_profile("p1", "Keep"));
        state.filter = "gateway".into();
        state.restore(&PanelState::default());
        assert!(state.filter.is_empty());
        assert!(state.tree.profiles.iter().any(|p| p.id == "p1"));
    }

    #[test]
    fn fake_host_records_status_and_persist() {
        let host = FakeHost::default();
        let _: &dyn Host = &host;
        assert!(host.statuses.borrow().is_empty());
        assert_eq!(*host.persisted.borrow(), 0);
    }
}
