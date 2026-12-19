use super::*;
#[cfg(test)]
use metroterm_ui::create_select_menu_height;

#[test]
fn floating_popups_clamp_into_the_desktop_work_area() {
    let visible = Bounds::new(point(px(0.0), px(0.0)), size(px(1440.0), px(860.0)));
    // Inside the work area: placement is untouched.
    let inside = Bounds::new(point(px(100.0), px(200.0)), size(px(300.0), px(400.0)));
    assert_eq!(clamp_to_visible_area(inside, visible), inside);
    // Overlapping a bottom panel (work area ends at y=860): shift up.
    let low = Bounds::new(point(px(100.0), px(600.0)), size(px(300.0), px(400.0)));
    let clamped = clamp_to_visible_area(low, visible);
    assert_eq!(clamped.origin, point(px(100.0), px(460.0)));
    assert_eq!(clamped.size, low.size);
    // Overlapping a top panel: shift down.
    let high = Bounds::new(point(px(100.0), px(-40.0)), size(px(300.0), px(120.0)));
    assert_eq!(
        clamp_to_visible_area(high, visible).origin,
        point(px(100.0), px(0.0))
    );
    // A surface taller than the work area stays pinned to the top instead
    // of producing an inverted clamp range.
    let tall = Bounds::new(point(px(0.0), px(700.0)), size(px(300.0), px(1000.0)));
    assert_eq!(
        clamp_to_visible_area(tall, visible).origin,
        point(px(0.0), px(0.0))
    );
}

#[test]
fn terminal_context_menu_matches_reference_groups_and_disabled_state() {
    let rows = terminal_text_context_rows(false, false);
    assert_eq!(
        rows.iter().map(|r| r.action).collect::<Vec<_>>(),
        vec![0, 1, 2, 3, 4, 6, 7, 5, 8, 9, 10, 11, 12, 13, 14, 15]
    );
    assert_eq!(
        rows.iter()
            .filter(|r| r.separator_before)
            .map(|r| r.action)
            .collect::<Vec<_>>(),
        vec![7, 5, 11, 14]
    );
    for action in [0, 2, 3, 5, 8] {
        assert!(!rows.iter().find(|r| r.action == action).unwrap().enabled);
        assert!(
            terminal_text_context_rows(true, true)
                .iter()
                .find(|r| r.action == action)
                .unwrap()
                .enabled
        );
    }
    assert_eq!(
        rows.iter().find(|r| r.action == 9).unwrap().icon,
        Some(IconName::Save)
    );
    assert_eq!(
        rows.iter().find(|r| r.action == 12).unwrap().icon,
        Some(IconName::Refresh)
    );
    assert_eq!(
        rows.iter().find(|r| r.action == 13).unwrap().icon,
        Some(IconName::Unplug)
    );
    assert_eq!(terminal_text_context_height(), popup_menu_height(16, 4));
}

#[test]
fn main_window_size_rejects_invalid_or_extreme_values() {
    assert!(
        SavedWindowSize {
            width: 1100.0,
            height: 680.0
        }
        .valid()
    );
    assert!(
        SavedWindowSize {
            width: 800.0,
            height: 520.0
        }
        .valid()
    );
    assert!(
        !SavedWindowSize {
            width: 799.0,
            height: 680.0
        }
        .valid()
    );
    assert!(
        !SavedWindowSize {
            width: 1100.0,
            height: 519.0
        }
        .valid()
    );
    assert!(
        !SavedWindowSize {
            width: 16385.0,
            height: 680.0
        }
        .valid()
    );
    assert!(
        !SavedWindowSize {
            width: f32::NAN,
            height: 680.0
        }
        .valid()
    );
    assert!(
        !SavedWindowSize {
            width: 1100.0,
            height: f32::INFINITY
        }
        .valid()
    );
}

#[test]
fn legacy_appearance_defaults_do_not_override_explicit_values() {
    let mut json = serde_json::json!({
        "version": 1,
        "current_window": 0,
        "explorer": ExplorerTree::default(),
        "windows": [],
    });
    let legacy: SavedWorkspaces = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(legacy.scrollback_lines, default_scrollback_lines());
    assert_eq!(legacy.background_opacity, 100);

    json["scrollback_lines"] = serde_json::json!(5_000);
    json["background_opacity"] = serde_json::json!(70);
    let explicit: SavedWorkspaces = serde_json::from_value(json).unwrap();
    assert_eq!(explicit.scrollback_lines, 5_000);
    assert_eq!(explicit.background_opacity, 70);
}

#[test]
fn exported_profile_is_versioned_and_round_trips_without_terminal_output() {
    let mut profile = ConnectionProfile::local_default();
    profile.name = "测试 session".into();
    profile.proxy = ProxySpec::Socks5 {
        host: "proxy.example".into(),
        port: 1080,
    };
    let json = export_profile_json(&profile).unwrap();
    let document: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(document["format"], "metroterm-session");
    assert_eq!(document["version"], 1);
    let restored: ConnectionProfile = serde_json::from_value(document["profile"].clone()).unwrap();
    assert_eq!(restored, profile);
    assert!(!json.contains("terminal_output"));
}

#[test]
fn keyword_highlight_setting_round_trips_and_old_layouts_default_on() {
    let mut layout = WorkbenchLayoutState::default();
    assert!(layout.highlight_keywords);
    let mut legacy = serde_json::to_value(&layout).unwrap();
    legacy.as_object_mut().unwrap().remove("highlight_keywords");
    assert!(
        serde_json::from_value::<WorkbenchLayoutState>(legacy)
            .unwrap()
            .highlight_keywords
    );
    layout.highlight_keywords = false;
    let restored: WorkbenchLayoutState =
        serde_json::from_slice(&serde_json::to_vec(&layout).unwrap()).unwrap();
    assert!(!restored.highlight_keywords);
    assert!(
        Workbench::top_menu_rows(TopMenu::View, &restored, true)
            .iter()
            .any(|row| matches!(
                row,
                TopMenuRow::Item {
                    code: 28,
                    checked: false,
                    ..
                }
            ))
    );
}

#[test]
fn window_menu_has_actions_and_correct_workspace_selection() {
    let one = vec![WorkWindow {
        name: "自定义".into(),
        state: None,
    }];
    let rows = Workbench::window_menu_rows(&one, 0);
    let items: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            TopMenuRow::Item {
                code,
                checked,
                disabled,
                label,
                shortcut,
                ..
            } => Some((*code, *checked, *disabled, label.as_str(), *shortcut)),
            _ => None,
        })
        .collect();
    assert_eq!(
        items.iter().map(|item| item.0).collect::<Vec<_>>(),
        vec![300, 301, 302, 303, 304, 1000]
    );
    assert!(!items[0].2 && !items[1].2 && items[2].2 && items[3].2 && items[4].2);
    assert_eq!(
        (items[5].1, items[5].3, items[5].4),
        (true, "自定义", "Ctrl+Shift+1")
    );
    let two = vec![
        WorkWindow {
            name: "A".into(),
            state: None,
        },
        WorkWindow {
            name: "B".into(),
            state: None,
        },
    ];
    let rows = Workbench::window_menu_rows(&two, 1);
    assert!(rows.iter().any(|row| matches!(
        row,
        TopMenuRow::Item {
            code: 1001,
            checked: true,
            shortcut: "Ctrl+Shift+2",
            ..
        }
    )));
    assert!(rows.iter().any(|row| matches!(
        row,
        TopMenuRow::Item {
            code: 302,
            disabled: false,
            ..
        }
    )));
    assert_eq!(TopMenu::ALL[4], TopMenu::Window);
    assert_eq!(TopMenu::ALL[5], TopMenu::Help);
}

#[test]
fn top_menu_height_counts_items_and_separators() {
    let item = TopMenuRow::Item {
        code: 1,
        icon: None,
        checked: false,
        label: "Item".into(),
        shortcut: "",
        submenu: None,
        disabled: false,
    };
    assert_eq!(top_menu_height(&[]), popup_menu_height(0, 0));
    assert_eq!(
        top_menu_height(&[item.clone(), TopMenuRow::Separator, item]),
        popup_menu_height(2, 1),
    );
}

#[test]
fn session_status_labels_distinguish_connecting_live_and_preview() {
    assert_eq!(
        session_status_label(SessionRuntimeState::Connecting, true, true),
        "Connecting"
    );
    assert_eq!(
        session_status_label(SessionRuntimeState::Online, true, true),
        "Running"
    );
    assert_eq!(
        session_status_label(SessionRuntimeState::Online, false, true),
        "Connected"
    );
    assert_eq!(
        session_status_label(SessionRuntimeState::Online, true, false),
        "Simulated"
    );
    assert_eq!(
        session_status_label(SessionRuntimeState::Online, false, false),
        "Simulated"
    );
    assert_eq!(
        session_status_label(SessionRuntimeState::Disconnected, false, true),
        "Disconnected"
    );
}

#[test]
fn popup_options_preserve_bounds_background_and_window_flags() {
    let bounds = Bounds::new(point(px(42.0), px(17.0)), size(px(200.0), px(90.0)));
    for background in [
        WindowBackgroundAppearance::Transparent,
        WindowBackgroundAppearance::Opaque,
    ] {
        let options = workbench_popup_options(bounds, WindowKind::PopUp, background);
        assert_eq!(options.window_bounds, Some(WindowBounds::Windowed(bounds)));
        assert_eq!(options.kind, WindowKind::PopUp);
        assert_eq!(options.window_background, background);
        assert!(options.titlebar.is_none());
        assert!(options.show);
        assert!(
            !options.focus
                && !options.is_movable
                && !options.is_resizable
                && !options.is_minimizable
        );
    }
}

#[test]
fn text_exports_never_replace_existing_files_and_report_errors() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("visible.txt");
    write_export_no_overwrite(&target, b"visible text").unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"visible text");
    let err = write_export_no_overwrite(&target, b"replacement").unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(&target).unwrap(), b"visible text");
    assert!(write_export_no_overwrite(&dir.path().join("missing").join("out"), b"text").is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let link = dir.path().join("link");
        symlink(&target, &link).unwrap();
        assert!(write_export_no_overwrite(&link, b"unsafe").is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"visible text");
        let dangling = dir.path().join("dangling");
        symlink(dir.path().join("missing-target"), &dangling).unwrap();
        assert!(write_export_no_overwrite(&dangling, b"unsafe").is_err());
        assert!(!dir.path().join("missing-target").exists());
        std::fs::remove_file(dangling).unwrap();
        let blocked = dir.path().join("blocked");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o500)).unwrap();
        if unsafe { libc::geteuid() } != 0 {
            assert_eq!(
                write_export_no_overwrite(&blocked.join("out"), b"text")
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::PermissionDenied
            );
        }
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        if cfg!(unix) { 3 } else { 1 }
    );
}

#[test]
fn confirmed_export_replaces_only_the_inspected_regular_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chosen.txt");
    std::fs::write(&path, b"original").unwrap();
    let expected = inspect_export_target(&path).unwrap();
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"original",
        "inspection alone must not write"
    );
    replace_export(&path, b"confirmed replacement", &expected).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"confirmed replacement");
    assert!(replace_export(&path, b"stale confirmation", &expected).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"confirmed replacement");
    let expected = inspect_export_target(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, b"different file").unwrap();
    assert!(replace_export(&path, b"not authorized", &expected).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"different file");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn confirmed_export_refuses_links_and_preserves_permissions() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chosen.txt");
    std::fs::write(&path, b"original").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
    let expected = inspect_export_target(&path).unwrap();
    replace_export(&path, b"changed", &expected).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o640
    );
    let link = dir.path().join("symlink");
    symlink(&path, &link).unwrap();
    assert!(inspect_export_target(&link).is_err());
    let hard = dir.path().join("hardlink");
    std::fs::hard_link(&path, &hard).unwrap();
    assert!(inspect_export_target(&path).is_err());
    assert_eq!(std::fs::read(&hard).unwrap(), b"changed");
    std::fs::remove_file(hard).unwrap();
    let expected = inspect_export_target(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    symlink(dir.path().join("missing"), &path).unwrap();
    assert!(replace_export(&path, b"bad", &expected).is_err());
    assert!(!dir.path().join("missing").exists());
}

#[test]
fn simultaneous_exports_never_clobber_the_winner() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("race.txt");
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
    let threads: Vec<_> = (0..8)
        .map(|i| {
            let path = path.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let text = format!("export-{i}");
                barrier.wait();
                (write_export_no_overwrite(&path, text.as_bytes()), text)
            })
        })
        .collect();
    let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    let winners: Vec<_> = results
        .iter()
        .filter(|(result, _)| result.is_ok())
        .collect();
    assert_eq!(winners.len(), 1);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), winners[0].1);
    assert!(
        results
            .iter()
            .filter_map(|(result, _)| result.as_ref().err())
            .all(|e| e.kind() == std::io::ErrorKind::AlreadyExists)
    );
}

#[test]
fn monitor_panel_label_is_consistent_in_english_and_chinese() {
    set_language(Language::English);
    assert_eq!(PanelRegistry::builtins().label(DockPanelView::Monitor), "Monitor");
    assert_eq!(tr_legacy(DockPanelView::Filer.label_zh()), "Files");
    // Existing dock tabs and switchers use the legacy-label bridge.
    assert_eq!(tr_legacy(DockPanelView::Monitor.label_zh()), "Monitor");
    assert_eq!(
        tr("Close {panel} tab").replace("{panel}", PanelRegistry::builtins().label(DockPanelView::Monitor)),
        "Close Monitor tab"
    );
    set_language(Language::Chinese);
    assert_eq!(PanelRegistry::builtins().label(DockPanelView::Monitor), "监视器");
    assert_eq!(tr_legacy(DockPanelView::Filer.label_zh()), "文件");
    assert_eq!(tr_legacy(DockPanelView::Monitor.label_zh()), "监视器");
    set_language(Language::English);
}

#[test]
fn tooltips_localize_dynamic_labels_without_translating_user_data() {
    set_language(Language::English);
    assert_eq!(
        tr("{menu} menu").replace("{menu}", tr(TopMenu::Session.label_en())),
        "Session menu"
    );
    assert_eq!(
        tr("Close {panel} tab").replace("{panel}", PanelRegistry::builtins().label(DockPanelView::Filer)),
        "Close Files tab"
    );
    assert_eq!(
        tr("Sort by {column}").replace("{column}", filer_column_label(FilerSortBy::Group)),
        "Sort by User group"
    );
    assert_eq!(
        workspace_tooltip("名称{count}", 1),
        "名称{count} · 1 tab; right-click to manage"
    );
    assert_eq!(
        workspace_tooltip("My {name}", 2),
        "My {name} · 2 tabs; right-click to manage"
    );
    assert_eq!(localized_filer_type("LOCK 文件"), "LOCK file");
    assert_eq!(localized_filer_type("XYZ 文件"), "XYZ file");
    assert_eq!(localized_filer_type("文件"), "Regular file");
    set_language(Language::Chinese);
    assert_eq!(
        tr("{menu} menu").replace("{menu}", tr(TopMenu::Session.label_en())),
        "会话菜单"
    );
    assert_eq!(
        tr("Close {panel} tab").replace("{panel}", PanelRegistry::builtins().label(DockPanelView::Filer)),
        "关闭文件标签页"
    );
    assert_eq!(
        workspace_tooltip("My {count}", 2),
        "My {count} · 2 个标签页；右键管理"
    );
    assert_eq!(localized_filer_type("XYZ 文件"), "XYZ 文件");
    assert_eq!(tr("Gold theme"), "黑金");
    set_language(Language::English);
}

#[test]
fn break_tab_moves_the_same_id_to_a_new_pane_without_losing_siblings() {
    let mut tree = TerminalSplit::leaf("a".to_owned());
    assert!(tree.clone().break_tab("a").is_none());
    tree.add_to_group("a", "b".to_owned());
    tree.add_to_group("a", "c".to_owned());
    let tree = tree.break_tab("b").unwrap();
    assert_eq!(tree.group("a"), Some(vec!["a".into(), "c".into()]));
    assert_eq!(tree.group("b"), Some(vec!["b".into()]));
    let mut leaves = Vec::new();
    tree.leaves(&mut leaves);
    assert_eq!(leaves, vec!["c", "b"]);
    let mut all = Vec::new();
    tree.all_ids(&mut all);
    assert_eq!(all, vec!["a", "c", "b"]);
}

#[test]
fn old_saved_tab_deserializes_without_default_title() {
    let tab = SavedTab {
        id: "old".into(),
        title: "custom".into(),
        default_title: None,
        profile: ConnectionProfile::local_default(),
    };
    let mut json = serde_json::to_value(&tab).unwrap();
    json.as_object_mut().unwrap().remove("default_title");
    let restored: SavedTab = serde_json::from_value(json).unwrap();
    assert!(restored.default_title.is_none());
}

#[test]
fn removing_group_tabs_preserves_other_panes_and_allows_empty_tree() {
    let mut first = TerminalSplit::leaf("a".to_owned());
    assert!(first.add_to_group("a", "b".to_owned()));
    let tree = TerminalSplit::Branch {
        vertical: false,
        ratio: 0.5,
        first: Box::new(first),
        second: Box::new(TerminalSplit::leaf("c".to_owned())),
    };
    assert_eq!(tree.group("a"), Some(vec!["a".to_owned(), "b".to_owned()]));
    let tree = tree.without("a").unwrap();
    assert_eq!(tree.group("b"), Some(vec!["b".to_owned()]));
    let tree = tree.without("b").unwrap();
    assert_eq!(tree.group("c"), Some(vec!["c".to_owned()]));
    assert!(tree.without("c").is_none());
}

#[test]
fn view_mode_and_tools_menu_order_matches_requested_layout() {
    let layout = WorkbenchLayoutState::default();
    let codes = |menu| {
        Workbench::top_menu_rows(menu, &layout, true)
            .into_iter()
            .filter_map(|row| match row {
                TopMenuRow::Item { code, .. } => Some(code),
                TopMenuRow::Separator => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(codes(TopMenu::View), vec![20, 21, 22, 28, 26, 29, 27]);
    assert_eq!(codes(TopMenu::Mode), vec![30, 31, 32]);
    assert_eq!(codes(TopMenu::Tools), vec![40, 42, 41]);
    let help = Workbench::top_menu_rows(TopMenu::Help, &layout, true);
    assert!(help.iter().any(|row| matches!(row, TopMenuRow::Item { code: 61, label, .. } if label == &format!("MetroTerm {}", env!("CARGO_PKG_VERSION")))));
    assert_eq!(env!("CARGO_PKG_VERSION"), "0.0.1");
}

#[test]
fn session_menu_matches_reference_layout_and_icons() {
    let rows = Workbench::session_menu_rows(true);
    assert_eq!(rows.len(), 19, "13 action items + 6 group separators");
    let items = rows
        .iter()
        .filter_map(|row| match row {
            TopMenuRow::Separator => None,
            TopMenuRow::Item {
                code,
                icon,
                label,
                shortcut,
                submenu,
                ..
            } => Some((*code, *icon, label.as_str(), *shortcut, *submenu)),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rows.iter()
            .filter(|r| matches!(r, TopMenuRow::Separator))
            .count(),
        6
    );
    assert_eq!(
        items,
        vec![
            (1, Some(IconName::Plus), "New Session…", "Alt+N", None),
            (2, Some(IconName::Copy), "Duplicate Session", "", None),
            (3, Some(IconName::Unplug), "Disconnect Session", "", None),
            (4, Some(IconName::Refresh), "Reconnect Session", "", None),
            (
                5,
                Some(IconName::History),
                "Open Recent",
                "",
                Some(SubMenuId::Recent)
            ),
            (
                17,
                Some(IconName::Save),
                "Save Session As…",
                "Ctrl+Shift+S",
                None
            ),
            (7, Some(IconName::Download), "Save Selection As…", "", None),
            (8, Some(IconName::Proxy), "Proxy…", "", None),
            (9, Some(IconName::Log), "Log", "", Some(SubMenuId::Log)),
            (10, None, "Preferences", "", Some(SubMenuId::Preferences)),
            (
                11,
                Some(IconName::Close),
                "Close View",
                "Ctrl+Shift+W",
                None
            ),
            (12, None, "Close All Views", "", None),
            (13, None, "Exit", "Alt+F4", None),
        ]
    );
    let empty = Workbench::session_menu_rows(false);
    for code in [2, 3, 4, 7, 11, 12, 17] {
        assert!(
            empty.iter().any(
                |r| matches!(r, TopMenuRow::Item { code: c, disabled: true, .. } if *c == code)
            )
        );
    }
}

#[test]
fn native_popup_position_is_anchor_relative_and_not_parent_clamped() {
    let parent = point(px(80.0), px(75.0));
    let anchor = Bounds::new(point(px(700.0), px(500.0)), size(px(100.0), px(24.0)));
    let origin = native_popup_origin(parent, anchor, METRO_SELECT_GAP, false);
    assert_eq!(origin.x, px(780.0));
    assert_eq!(origin.y, px(599.0 + METRO_SELECT_GAP));
    assert!(origin.y > parent.y + px(520.0));
    let click = Bounds::new(point(px(725.0), px(495.0)), size(px(1.0), px(1.0)));
    let context_origin = native_popup_origin(parent, click, 0.0, true);
    assert_eq!(context_origin, point(px(805.0), px(570.0)));
    let surface = shadowed_popup_bounds(context_origin, size(px(196.0), px(178.0)));
    let inset = px(metroterm_ui::METRO_COMPACT_SHADOW_INSET);
    assert_eq!(surface.origin + point(inset, inset), context_origin);
    assert_eq!(
        surface.size,
        size(px(196.0) + 2.0 * inset, px(178.0) + 2.0 * inset)
    );
    assert!(compact_shadow_hit(point(px(0.0), px(20.0)), surface.size));
    assert!(!compact_shadow_hit(point(inset, inset), surface.size));
}

#[test]
fn submenu_left_shadow_starts_after_parent_hit_area() {
    let parent = point(px(100.0), px(200.0));
    let row = Bounds::new(point(px(10.0), px(80.0)), size(px(250.0), px(26.0)));
    let inset = px(metroterm_ui::METRO_COMPACT_SHADOW_INSET);
    let surface = submenu_shadowed_popup_bounds(parent, row, size(px(200.0), px(100.0)));
    assert_eq!(surface.origin.x, parent.x + row.origin.x + row.size.width);
    assert_eq!(
        surface.origin.y + inset,
        parent.y + row.origin.y - px(MENU_SUBMENU_RAISE)
    );
    assert_eq!(
        surface.size,
        size(px(200.0) + 2.0 * inset, px(100.0) + 2.0 * inset)
    );
}

#[test]
fn compact_shadow_clicks_dismiss_only_outside_the_panel() {
    let surface = size(px(214.0), px(196.0));
    for (x, y) in [(0.0, 50.0), (213.0, 50.0), (50.0, 0.0), (50.0, 195.0)] {
        assert!(compact_shadow_hit(point(px(x), px(y)), surface));
    }
    for (x, y) in [(9.0, 9.0), (204.0, 186.0), (100.0, 100.0)] {
        assert!(!compact_shadow_hit(point(px(x), px(y)), surface));
    }
}

#[test]
fn filer_send_paths_quotes_local_and_remote_text() {
    // Local and remote paths both arrive as text; remote paths are not
    // local filesystem paths, so no `is_absolute` check applies.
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
    // Rejected input never looks like a successful send.
    assert!(quote_filer_paths(&[], false).is_none());
    assert!(quote_filer_paths(&["".into()], false).is_none());
    assert!(quote_filer_paths(&["/a\n".into()], false).is_none());
}

#[test]
fn filer_more_menu_is_identical_for_every_transport() {
    // The local menu is the reference: both transports render exactly these
    // labels in this order; capabilities only change enablement.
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
fn filer_row_menu_is_shared_and_only_transfer_items_differ() {
    let local = filer_row_menu(
        true,
        FilerRowMenuCaps {
            selected: true,
            can_mutate: true,
            can_rename: true,
            can_create_folder: true,
            can_download: false,
            can_upload: false,
            has_home: true,
        },
    );
    let remote = filer_row_menu(
        true,
        FilerRowMenuCaps {
            selected: true,
            can_mutate: true,
            can_rename: true,
            can_create_folder: true,
            can_download: true,
            can_upload: true,
            has_home: true,
        },
    );
    // Local listings are already the local filesystem: no upload/download.
    assert!(!local.iter().any(|row| row.action == 7));
    assert!(!local.iter().any(|row| row.action == 11));
    // Remote listings add exactly those two transfer items.
    assert!(remote.iter().any(|row| row.action == 7));
    assert!(remote.iter().any(|row| row.action == 11));
    let local_actions: Vec<_> = local.iter().map(|row| row.action).collect();
    let remote_actions: Vec<_> = remote
        .iter()
        .map(|row| row.action)
        .filter(|action| *action != 7 && *action != 11)
        .collect();
    assert_eq!(local_actions, remote_actions);
    assert_eq!(local[0].icon, IconName::Folder);
    assert!(local.iter().any(|row| row.action == 10 && row.enabled));
    assert_eq!(
        filer_row_menu(false, FilerRowMenuCaps::default())[0].icon,
        IconName::File
    );
}

#[test]
fn sender_target_popup_aligns_horizontally_and_opens_below_by_default() {
    let menu_h = create_select_menu_height(SenderTargetMode::ALL.len());
    // Standard workbench geometry (`win_h = 980`, sender toolbar at `y = 816`, `h = 24`):
    let (left, width, top, _, opens_down) =
        Workbench::resolve_sender_target_popup_rect(512.0, 816.0, 148.0, 24.0, menu_h, 980.0);
    assert!(opens_down, "dropdown should open below trigger by default");
    assert_eq!(left, 512.0, "left edge must align with target select box");
    assert_eq!(width, 148.0, "width must match target select box");
    assert_eq!(top, 846.0, "top must sit 6px below target select box");

    // Tight bottom edge (`by = 930` in `win_h = 980`) flips upward cleanly while keeping x/w aligned:
    let (left2, width2, top2, _, opens_down2) =
        Workbench::resolve_sender_target_popup_rect(512.0, 930.0, 148.0, 24.0, menu_h, 980.0);
    assert!(
        !opens_down2,
        "dropdown flips upward only when bottom space is insufficient"
    );
    assert_eq!(left2, 512.0);
    assert_eq!(width2, 148.0);
    assert_eq!(top2, 930.0 - menu_h - 6.0);

    // Exact width parity with trigger outer border (`bw = 132.0` or `bw = 180.0`):
    let (left3, width3, _, _, _) =
        Workbench::resolve_sender_target_popup_rect(420.0, 816.0, 132.0, 24.0, menu_h, 980.0);
    assert_eq!(left3, 420.0);
    assert_eq!(
        width3, 132.0,
        "dropdown width must match trigger outer width exactly"
    );
}

#[test]
fn metro_tooltip_delay_is_one_point_five_seconds() {
    assert_eq!(
        metroterm_ui::METRO_TOOLTIP_DELAY,
        Duration::from_millis(1500)
    );
}

#[test]
fn stepper_arrows_distinguish_disabled_normal_focus_and_hover() {
    let dark = MetroTheme::for_mode(MetroThemeMode::Dark).ui;
    let disabled = Workbench::resolve_stepper_arrow_rgb(&dark, true, true, true, true);
    let normal = Workbench::resolve_stepper_arrow_rgb(&dark, false, false, false, false);
    let focused = Workbench::resolve_stepper_arrow_rgb(&dark, false, true, false, false);
    let box_hov = Workbench::resolve_stepper_arrow_rgb(&dark, false, false, true, false);
    let btn_hov = Workbench::resolve_stepper_arrow_rgb(&dark, false, true, true, true);

    assert_eq!(disabled, dark.stepper_disabled);
    assert_eq!(normal, dark.stepper_normal);
    assert_eq!(focused, dark.control_focus);
    assert_eq!(box_hov, dark.control_focus);
    assert_eq!(btn_hov, dark.ink);
    assert_ne!(disabled, normal);
    assert_ne!(normal, focused);
    assert_ne!(focused, btn_hov);
}

#[test]
fn filer_copy_preserves_links_and_does_not_overwrite() {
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
fn dialog_chrome_tracks_actual_window_decorations() {
    assert!(MetroDialogWindow::uses_custom_chrome(Decorations::Client {
        tiling: Tiling::tiled(),
    }));
    assert_eq!(
        MetroDialogWindow::uses_custom_chrome(Decorations::Server),
        !cfg!(target_os = "linux"),
    );
}

#[test]
fn window_shadow_has_a_smooth_visible_fade_within_the_inset() {
    for mode in MetroThemeMode::ALL {
        let ui = MetroTheme::for_mode(mode).ui;
        let shadows = Workbench::window_shadows(&ui);
        assert_eq!(shadows.len(), 1);
        let shadow = &shadows[0];
        assert!((shadow.color.a - 118.0 / 255.0).abs() < 0.001);
        assert_eq!(shadow.blur_radius, px(3.0));
        assert_eq!(shadow.spread_radius, px(0.0));
        // Even on every edge: no vertical/horizontal offset.
        assert_eq!(shadow.offset.x, px(0.0));
        assert_eq!(shadow.offset.y, px(0.0));
        // The whole fade must finish (fully transparent) before the window
        // edge so the margin does not cut the shadow off abruptly.
        assert!(shadow.blur_radius * 3.0 + shadow.offset.y <= px(WINDOW_SHADOW_INSET));
    }
}

#[test]
fn floating_menus_produce_layered_drop_shadow_for_all_themes() {
    for mode in [
        MetroThemeMode::Dark,
        MetroThemeMode::Light,
        MetroThemeMode::Gold,
    ] {
        let ui = MetroTheme::for_mode(mode).ui;
        let shadows = Workbench::floating_menu_shadows(&ui);
        assert_eq!(shadows.len(), 2);
        assert!(shadows[0].blur_radius > px(12.0));
        assert!(shadows[0].color.a > 0.05);
        assert!(!shadows[0].inset);
    }
}

#[test]
fn clearing_shortcut_status_preserves_newer_messages() {
    let mut prefix = "Ctrl+B".to_owned();
    clear_shortcut_status(&mut prefix);
    assert!(prefix.is_empty());
    let mut newer = "Connection closed".to_owned();
    clear_shortcut_status(&mut newer);
    assert_eq!(newer, "Connection closed");
    clear_shortcut_status(&mut prefix);
    assert!(prefix.is_empty());
}

#[test]
fn shortcut_prefix_expires_at_deadline_and_rejects_changed_context() {
    let now = Instant::now();
    let mut state = ShortcutPrefix::default();
    let first = state.start(now, 1, "tab-a".into());
    assert!(state.valid_for(now + Duration::from_millis(2999), 1, Some("tab-a")));
    assert!(!state.valid_for(now + SHORTCUT_PREFIX_TIMEOUT, 1, Some("tab-a")));
    assert!(!state.valid_for(now, 2, Some("tab-a")));
    assert!(!state.valid_for(now, 1, Some("tab-b")));
    assert!(!state.valid_for(now, 1, None));
    assert!(!state.expire(first, now + Duration::from_millis(2999)));
    assert!(state.expire(first, now + SHORTCUT_PREFIX_TIMEOUT));
    assert!(!state.cancel());
}

#[test]
fn old_shortcut_timer_cannot_cancel_a_new_prefix() {
    let now = Instant::now();
    let mut state = ShortcutPrefix::default();
    let old = state.start(now, 0, "tab-a".into());
    state.cancel();
    let next = state.start(now + Duration::from_secs(1), 0, "tab-a".into());
    assert_ne!(old, next);
    assert!(!state.expire(old, now + SHORTCUT_PREFIX_TIMEOUT));
    assert!(state.valid_for(now + SHORTCUT_PREFIX_TIMEOUT, 0, Some("tab-a")));
    assert!(state.expire(next, now + SHORTCUT_PREFIX_TIMEOUT + Duration::from_secs(1)));
}

#[test]
fn shortcut_commands_recognize_only_supported_followups() {
    let mut modifiers = gpui::Modifiers::default();
    assert!(is_tmux_command("%", &modifiers));
    assert!(is_tmux_command("exclam", &modifiers));
    assert!(!is_tmux_command("q", &modifiers));
    assert!(!is_tmux_command("b", &modifiers));
    for key in [";", "{", "}", "&", ",", "0", "9", "arrowleft"] {
        assert!(is_tmux_command(key, &modifiers), "{key}");
    }
    modifiers.control = true;
    assert!(is_tmux_command("b", &modifiers));
    assert!(is_tmux_command("left", &modifiers));
    assert!(!is_tmux_command("c", &modifiers));
    modifiers.alt = true;
    assert!(!is_tmux_command("b", &modifiers));
    assert!(!is_tmux_command("left", &modifiers));
    modifiers.control = false;
    assert!(is_tmux_command("right", &modifiers));
    assert!(!is_tmux_command("x", &modifiers));
    modifiers.alt = false;
    modifiers.shift = true;
    assert!(!is_tmux_command("x", &modifiers));
    assert!(!is_tmux_command("1", &modifiers));
    assert!(is_tmux_command("%", &modifiers));
}

#[test]
fn dialog_select_popups_keep_natural_height_without_parent_limits() {
    assert_eq!(
        dialog_select_popup_row_count(DialogSelectPopup::Folder, 100, 3, 0, 0),
        100
    );
    assert_eq!(
        dialog_select_popup_row_count(DialogSelectPopup::Shell, 100, 3, 0, 0),
        4
    );
    assert_eq!(
        dialog_select_popup_row_count(DialogSelectPopup::Term, 100, 3, 0, 0),
        TERM_CHOICES.len() + 1,
        "TERM popup offers the default plus preset terminal types"
    );
    assert_eq!(
        dialog_select_popup_row_count(DialogSelectPopup::LogLevel, 100, 3, 0, 0),
        LogLevel::ALL.len()
    );
    assert_eq!(
        dialog_select_popup_row_count(DialogSelectPopup::TerminalFont, 100, 3, 0, 0),
        1,
        "font popup always offers the automatic entry"
    );
    assert_eq!(
        dialog_select_popup_row_count(DialogSelectPopup::TerminalFont, 100, 3, 7, 0),
        8
    );
    assert!(create_select_menu_height(100) > create_select_menu_height(4));
}

#[test]
fn pane_settings_popup_right_aligns_to_sliders_button_and_clamps_inside_window() {
    // Standard left filer pane settings button (`x = 290`, `w = 22`, `y = 492`, `h = 22`)
    let (left, width, top, opens_down) = Workbench::resolve_pane_settings_popup_rect(
        290.0, 492.0, 22.0, 22.0, 176.0, 197.0, 1440.0, 900.0,
    );
    assert!(opens_down);
    assert_eq!(width, 176.0);
    assert_eq!(left, 290.0 + 22.0 - 176.0);
    assert_eq!(top, 492.0 + 22.0 + 6.0);

    // Footer pane near bottom edge flips upward cleanly
    let (_, _, top_up, opens_down_up) = Workbench::resolve_pane_settings_popup_rect(
        1380.0, 740.0, 22.0, 22.0, 176.0, 197.0, 1440.0, 900.0,
    );
    assert!(!opens_down_up);
    assert_eq!(top_up, 740.0 - 197.0 - 6.0);
}

#[test]
fn all_modals_define_distinct_child_window_dimensions_and_titles() {
    for modal in [
        ActiveModal::CommandPalette,
        ActiveModal::NewSession,
        ActiveModal::Settings,
        ActiveModal::Tunnels,
        ActiveModal::Snippets,
        ActiveModal::About,
        ActiveModal::JumpHost,
    ] {
        let (w, h) = Workbench::modal_window_size(modal);
        assert!(w >= 440.0 && h >= 200.0);
        assert!(!Workbench::modal_title(modal).is_empty());
    }
}

#[test]
fn proxy_kinds_and_auth_methods_expose_menu_labels_and_details() {
    assert_eq!(ProxyKind::ALL.len(), 5);
    assert_eq!(ProxyKind::default(), ProxyKind::None);
    // "NO PROXY" is first in the menu and is the default selection.
    assert_eq!(ProxyKind::ALL[0], ProxyKind::None);
    assert_eq!(ProxyKind::ALL[0].label(), "NO PROXY");
    assert_eq!(ProxyKind::JumpHost.label(), "JUMP HOST");
    assert_eq!(ProxyKind::JumpHost.detail(), "through an SSH session");
    // Every kind has a distinct, non-empty label and detail.
    let mut labels = HashSet::new();
    for kind in ProxyKind::ALL {
        assert!(!kind.label().is_empty() && !kind.detail().is_empty());
        assert!(labels.insert(kind.label()));
    }
    assert_eq!(SshAuthPreference::ALL.len(), 5);
    assert_eq!(SshAuthPreference::default(), SshAuthPreference::Auto);
    assert_eq!(SshAuthPreference::PrivateKey.label(), "Public key");
    let mut methods = HashSet::new();
    for method in SshAuthPreference::ALL {
        assert!(methods.insert(method.label()));
    }
}

#[test]
fn monitor_sort_slot_keeps_a_fixed_width_so_titles_do_not_shift() {
    // The header reserves the same 14px slot whether or not a column is
    // sorted; this constant is what the renderer uses.
    assert_eq!(monitor::MONITOR_SORT_SLOT_PX, 14.0);
}
