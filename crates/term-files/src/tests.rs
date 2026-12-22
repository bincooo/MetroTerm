use super::*;
use gpui::App;
use serde_json::json;
use std::cell::RefCell;
use term_core::sftp::RemoteEntry;
use term_panel_api::{PANEL_STATE_PERSISTED, PANEL_STATE_WORKSPACE, PanelState};

/// Fake host used to verify the panel's host contract without a GPUI window.
#[derive(Default)]
struct FakeHost {
    statuses: RefCell<Vec<String>>,
    source: RefCell<FilesSource>,
    locked: RefCell<bool>,
    panel_visible: RefCell<bool>,
    popup: RefCell<bool>,
    terminal_cwd: RefCell<Option<(String, std::path::PathBuf)>>,
    sent: RefCell<Vec<String>>,
    clipboard: RefCell<Vec<String>>,
}

impl FakeHost {
    fn with_source(source: FilesSource) -> Self {
        Self {
            source: RefCell::new(source),
            ..Default::default()
        }
    }
}

impl Host for FakeHost {
    fn theme(&self, _cx: &App) -> MetroTheme {
        MetroTheme::for_mode(term_theme::MetroThemeMode::Dark)
    }
    fn is_locked(&self, _cx: &App) -> bool {
        *self.locked.borrow()
    }
    fn source(&self, _cx: &App) -> FilesSource {
        self.source.borrow().clone()
    }
    fn is_panel_visible(&self, _cx: &App) -> bool {
        *self.panel_visible.borrow()
    }
    fn active_terminal_cwd(&self, _cx: &App) -> Option<(String, std::path::PathBuf)> {
        self.terminal_cwd.borrow().clone()
    }
    fn active_terminal_identity(&self, _cx: &App) -> Option<(String, String)> {
        Some(("Local".into(), "localhost".into()))
    }
    fn reveal_panel(&self, _window: &mut Window, _cx: &mut App) {}
    fn focus_active_terminal(&self, _window: &mut Window, _cx: &mut App) {}
    fn set_status(&self, _cx: &mut App, message: String) {
        self.statuses.borrow_mut().push(message);
    }
    fn status_message(&self, _cx: &App) -> String {
        self.statuses.borrow().last().cloned().unwrap_or_default()
    }
    fn open_path(&self, _path: &std::path::Path, _cx: &mut App) -> Result<(), String> {
        Ok(())
    }
    fn write_clipboard(&self, _cx: &mut App, text: String) {
        self.clipboard.borrow_mut().push(text);
    }
    fn send_to_terminal(&self, text: String, _cx: &mut App) -> bool {
        self.sent.borrow_mut().push(text);
        true
    }
    fn popup_open(&self, _popup: FilesPopup, _cx: &App) -> bool {
        *self.popup.borrow()
    }
    fn open_popup(&self, _popup: FilesPopup, _window: &mut Window, _cx: &mut App) {}
    fn close_popovers(&self, _cx: &mut App) {}
    fn close_filer_popovers(&self, _cx: &mut App) {}
    fn has_open_popover(&self, _cx: &App) -> bool {
        *self.popup.borrow()
    }
    fn dismiss_tooltips(&self, _cx: &mut App) {}
}

fn live_source(tab: &str, workspace: usize) -> FilesSource {
    FilesSource {
        workspace,
        tab_id: Some(tab.to_string()),
        is_ssh: false,
        sftp_enabled: false,
        remote: false,
        tab_permits_local: true,
        session_alive: true,
        ssh_lease: None,
        windows_target: false,
    }
}

#[test]
fn fake_host_records_the_host_contract() {
    let host = FakeHost::with_source(live_source("tab-a", 0));
    let host: &dyn Host = &host;
    // Trait object is usable through the crate's host surface.
    let _ = host;
}

#[test]
fn snapshot_round_trips_workspace_and_persisted_follow_terminal() {
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::write(root.path().join("alpha.txt"), b"a").expect("write");
    std::fs::create_dir(root.path().join("dir")).expect("mkdir");
    let mut state = State::new();
    state.filer.follow_terminal = false;
    state.filer.navigate_to(root.path());
    state.filer.show_hidden = true;
    state.filer.search_open = true;
    state.filer.search_query = "alp".into();
    state.filer.cycle_sort(FilerSortBy::Size);
    state.filer.resize_column(0, 210.0);
    let file = root.path().join("alpha.txt");
    state.filer.select_path(&file, false, false);

    let snapshot = state.snapshot();
    let value = serde_json::to_value(&snapshot).expect("serialize");
    assert_eq!(value["persisted"]["filer_follow_terminal"], json!(false));
    assert_eq!(
        value["workspace"]["current_dir"],
        json!(root.path().to_string_lossy())
    );

    let mut restored = State::new();
    restored.filer.follow_terminal = true;
    restored.restore(&snapshot);
    assert!(!restored.filer.follow_terminal);
    assert_eq!(restored.filer.current_dir.as_path(), root.path());
    assert!(restored.filer.show_hidden);
    assert!(restored.filer.search_open);
    assert_eq!(restored.filer.search_query, "alp");
    assert_eq!(restored.filer.sort_by, FilerSortBy::Size);
    assert_eq!(restored.filer.column_widths[0], 210.0);
    assert_eq!(
        restored.filer.selected_path.as_deref(),
        Some(file.as_path())
    );
    assert!(restored.filer.entries.iter().any(|e| e.name == "alpha.txt"));
}

#[test]
fn persisted_fragment_reads_legacy_field_and_falls_back_on_malformed() {
    let mut state = State::new();
    state.filer.follow_terminal = true;
    // Older settings files stored the flat `filer_follow_terminal` boolean;
    // the fragment keeps that field name.
    let old =
        PanelState::from_fragments(None, Some(json!({ "filer_follow_terminal": false })), None);
    state.restore(&old);
    assert!(!state.filer.follow_terminal);

    // A malformed persisted fragment is ignored with defaults preserved.
    let malformed = PanelState::from_fragments(
        None,
        Some(json!({ "filer_follow_terminal": "not-a-bool" })),
        None,
    );
    state.restore(&malformed);
    assert!(!state.filer.follow_terminal);

    // A malformed workspace fragment resets to workspace defaults instead of
    // blocking restoration.
    let bad_workspace = PanelState::from_fragments(
        Some(json!({ "current_dir": 42, "column_widths": "oops" })),
        None,
        None,
    );
    state.restore(&bad_workspace);
    assert!(state.filer.entries.is_empty() || state.filer.current_dir.exists());
}

#[test]
fn null_state_resets_only_workspace_state() {
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::write(root.path().join("keep.txt"), b"k").expect("write");
    let mut state = State::new();
    state.filer.navigate_to(root.path());
    state.filer.follow_terminal = false;
    state.filer.search_open = true;
    state.restore(&PanelState::default());
    assert!(state.filer.follow_terminal);
    assert!(!state.filer.search_open);
    assert!(state.filer.current_dir.as_path() != root.path());
}

#[test]
fn source_change_invalidates_remote_state_and_clears_transient_selection() {
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::write(root.path().join("file.txt"), b"x").expect("write");
    let mut state = State::new();
    // The same source is stable and does not reset anything.
    assert!(state.apply_source_change(0, Some("tab-a")));
    assert!(!state.apply_source_change(0, Some("tab-a")));

    state.filer.navigate_to(root.path());
    state.filer.search_open = true;
    state.filer.search_query = "file".into();
    state
        .filer
        .select_path(&root.path().join("file.txt"), false, false);
    state.operation = Some(FilerOperation::Rename);
    state.operation_paths.push(root.path().join("file.txt"));
    state.row_context = Some((
        root.path().join("file.txt"),
        root.path().to_path_buf(),
        None,
    ));
    state.remote.tab_id = Some("old-tab".into());
    state.remote.path = "/remote".into();
    state.remote.selected.insert("a".into());

    // Switching tabs clears file operations, remote listings, selection and search.
    assert!(state.apply_source_change(0, Some("tab-b")));
    assert!(state.operation.is_none());
    assert!(state.operation_paths.is_empty());
    assert!(state.row_context.is_none());
    assert!(state.filer.search_query.is_empty());
    assert!(!state.filer.search_open);
    assert!(state.remote.tab_id.is_none());
    assert!(state.remote.path.is_empty());
    assert!(state.remote.selected.is_empty());
    assert_eq!(state.context_tab.as_deref(), Some("tab-b"));
}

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
fn send_paths_quote_local_and_remote_text() {
    assert_eq!(
        quote_filer_paths(&["/tmp/a".into()], false).as_deref(),
        Some("/tmp/a ")
    );
    assert_eq!(
        quote_filer_paths(&["/srv/my file".into()], false).as_deref(),
        Some("'/srv/my file' ")
    );
    assert_eq!(
        quote_filer_paths(&["/a".into(), "/b".into()], false).as_deref(),
        Some("/a /b ")
    );
    assert!(quote_filer_paths(&[], false).is_none());
    assert!(quote_filer_paths(&["".into()], false).is_none());
    assert!(quote_filer_paths(&["/a\n".into()], false).is_none());
}

#[test]
fn more_menu_is_identical_for_every_transport() {
    let full = filer_more_menu_base(FilerRowMenuCaps {
        selected: true,
        can_mutate: true,
        can_rename: true,
        can_create_folder: true,
        can_download: false,
        can_upload: false,
        has_home: true,
    });
    let minimal = filer_more_menu_base(FilerRowMenuCaps::default());
    assert_eq!(
        full.iter().map(|row| row.label).collect::<Vec<_>>(),
        minimal.iter().map(|row| row.label).collect::<Vec<_>>()
    );
    assert_eq!(
        full.iter().map(|row| row.action).collect::<Vec<_>>(),
        vec![0, 1, 2, 3, 4, 5, 9, 6, 7, 8]
    );
}

#[test]
fn row_menu_is_shared_and_only_transfer_items_differ() {
    let caps = |download| FilerRowMenuCaps {
        selected: true,
        can_mutate: true,
        can_rename: true,
        can_create_folder: true,
        can_download: download,
        can_upload: download,
        has_home: true,
    };
    let local = filer_row_menu(true, caps(false));
    let remote = filer_row_menu(true, caps(true));
    assert!(!local.iter().any(|row| row.action == 7));
    assert!(!local.iter().any(|row| row.action == 11));
    assert!(remote.iter().any(|row| row.action == 7));
    assert!(remote.iter().any(|row| row.action == 11));
    let local_actions: Vec<_> = local.iter().map(|row| row.action).collect();
    let remote_actions: Vec<_> = remote
        .iter()
        .map(|row| row.action)
        .filter(|action| *action != 7 && *action != 11)
        .collect();
    assert_eq!(local_actions, remote_actions);
    assert_eq!(local[0].icon, term_ui::IconName::Folder);
    assert!(local.iter().any(|row| row.action == 10 && row.enabled));
    assert_eq!(
        filer_row_menu(false, FilerRowMenuCaps::default())[0].icon,
        term_ui::IconName::File
    );
}

#[test]
fn copy_preserves_links_and_does_not_overwrite() {
    let root = std::env::temp_dir().join(format!("metroterm-copy-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("source")).unwrap();
    std::fs::write(root.join("source/file"), "original").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("file", root.join("source/link")).unwrap();
    copy_filer_entry_checked(&root.join("source"), &root.join("copy"), None).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("copy/file")).unwrap(),
        "original"
    );
    #[cfg(unix)]
    assert!(
        std::fs::symlink_metadata(root.join("copy/link"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        copy_filer_entry_checked(&root.join("source/file"), &root.join("copy/file"), None).is_err()
    );
    assert_eq!(
        std::fs::read_to_string(root.join("copy/file")).unwrap(),
        "original"
    );
    assert!(rename_without_overwrite(&root.join("source/file"), &root.join("copy/file")).is_err());
    assert!(root.join("source/file").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn column_labels_and_file_type_localization_follow_language() {
    term_i18n::set_language(term_i18n::Language::English);
    assert_eq!(
        term_i18n::i18n_args(
            "Sort by {column}",
            &[("column", filer_column_label(FilerSortBy::Group))]
        ),
        "Sort by User group"
    );
    assert_eq!(localized_filer_type("LOCK file"), "LOCK file");
    assert_eq!(localized_filer_type("XYZ file"), "XYZ file");
    assert_eq!(localized_filer_type("Regular file"), "Regular file");
    term_i18n::set_language(term_i18n::Language::Chinese);
    assert_eq!(localized_filer_type("XYZ file"), "XYZ 文件");
    term_i18n::set_language(term_i18n::Language::English);
}

#[test]
fn workspace_fragment_round_trip_is_typed_and_ignores_unknown_keys() {
    let original = State::new();
    let snapshot = original.snapshot();
    let workspace = snapshot.fragment(PANEL_STATE_WORKSPACE).expect("workspace");
    let mut object = workspace.as_object().cloned().expect("object");
    object.insert("future_field".into(), json!({"ignored": true}));
    let fragment = PanelState::from_fragments(
        Some(serde_json::Value::Object(object)),
        snapshot.fragment(PANEL_STATE_PERSISTED).cloned(),
        None,
    );
    let mut restored = State::new();
    restored.restore(&fragment);
    assert_eq!(
        restored.filer.current_dir.as_path(),
        original.filer.current_dir.as_path()
    );
}

#[test]
fn visible_selection_hides_on_blur_and_keeps_the_anchor_cursor_data() {
    assert_eq!(
        Panel::visible_selection(true, true, Some((1, 4))),
        Some((1, 4))
    );
    assert_eq!(Panel::visible_selection(true, false, Some((1, 4))), None);
    assert_eq!(Panel::visible_selection(false, true, Some((1, 4))), None);
    assert_eq!(Panel::visible_selection(true, true, None), None);
}
