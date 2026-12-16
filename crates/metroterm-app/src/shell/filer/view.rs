//! Shared Files panel UI — one implementation for every transport.
//!
//! Layout, wording, formatting, sorting, selection and the footer are written
//! once here. Transports provide only two small interfaces:
//!
//! * [`FilerSource`] – raw data: rows, path text, selection, sort, status note.
//! * [`FilerBackend`] – primitives: navigate/open/refresh/select/context, the
//!   "More file options" items, and whether terminal-follow features apply.
//!
//! `LocalFiler` (filesystem) and `RemoteFiler` (SFTP) are zero-sized types that
//! implement both; `Workbench` picks one in `filer_source` / `filer_backend`.
use super::*;
use gpui::Point;

/// Items of the Filer row context menu. One definition for every transport;
/// capabilities decide what is enabled and which verbs apply.
pub(crate) fn filer_row_menu(is_dir: bool, caps: FilerRowMenuCaps) -> Vec<FilerMenuRow> {
    let row = |action, id, icon, label, hint, enabled, separator_before| FilerMenuRow {
        action,
        id,
        icon,
        label,
        hint,
        enabled,
        separator_before,
    };
    let selected = caps.selected;
    vec![
        row(
            0,
            "filer-context-item",
            if is_dir {
                IconName::Folder
            } else {
                IconName::File
            },
            "Open",
            "Enter",
            true,
            false,
        ),
        // Rename / new folder / copy-folder-path are local-only capabilities.
        row(
            1,
            "filer-context-item",
            IconName::Rename,
            "Rename",
            "F2",
            selected && caps.can_rename,
            false,
        ),
        row(
            2,
            "filer-context-item",
            IconName::Trash,
            "Delete",
            "Del",
            selected && caps.can_mutate,
            false,
        ),
        row(
            3,
            "filer-context-item",
            IconName::FolderMove,
            "Move to...",
            "",
            selected && caps.can_mutate,
            false,
        ),
        row(
            4,
            "filer-context-item",
            IconName::FolderCopy,
            "Copy to...",
            "",
            selected && caps.can_mutate,
            false,
        ),
        row(
            5,
            "filer-context-item",
            IconName::Copy,
            "Copy path",
            "",
            true,
            false,
        ),
        row(
            6,
            "filer-context-item",
            IconName::FolderPlus,
            "New folder",
            "",
            caps.can_create_folder,
            true,
        ),
        // Upload exists only where the listing is not already the local
        // filesystem; the local listing copies through "Copy to...".
        row(
            7,
            "filer-context-item",
            IconName::Upload,
            "Upload here…",
            "",
            caps.can_upload,
            false,
        ),
        // Only transports that can copy entries to the local filesystem show a
        // download item; the local listing already is the local filesystem.
        row(
            11,
            "filer-context-item",
            IconName::Download,
            "Download",
            "",
            selected,
            false,
        ),
        row(
            8,
            "filer-context-item",
            IconName::Home,
            "Home folder",
            "",
            caps.has_home,
            false,
        ),
        row(
            9,
            "filer-context-item",
            IconName::Copy,
            "Copy folder path",
            "",
            true,
            false,
        ),
        row(
            10,
            "filer-context-item",
            IconName::Refresh,
            "Refresh",
            "F5",
            true,
            false,
        ),
    ]
    .into_iter()
    .filter(|row| (row.action != 11 || caps.can_download) && (row.action != 7 || caps.can_upload))
    .collect()
}

/// Items of the "More file options" menu. The local menu is the reference and
/// both transports show exactly these items.
pub(crate) fn filer_more_menu_base(caps: FilerRowMenuCaps) -> Vec<FilerMenuRow> {
    let row = |action, id, icon, label, hint, enabled, separator_before| FilerMenuRow {
        action,
        id,
        icon,
        label,
        hint,
        enabled,
        separator_before,
    };
    vec![
        row(
            0,
            "native-fl-search",
            IconName::Search,
            "搜索...",
            "Ctrl+F",
            true,
            false,
        ),
        row(
            1,
            "native-fl-create",
            IconName::FolderPlus,
            "新建文件夹",
            "",
            caps.can_create_folder,
            false,
        ),
        row(
            2,
            "native-fl-rename",
            IconName::Rename,
            "重命名",
            "F2",
            caps.selected && caps.can_rename,
            false,
        ),
        row(
            3,
            "native-fl-delete",
            IconName::Trash,
            "Delete",
            "Del",
            caps.selected && caps.can_mutate,
            false,
        ),
        row(
            4,
            "native-fl-move",
            IconName::FolderMove,
            "移动到...",
            "",
            caps.selected && caps.can_mutate,
            false,
        ),
        row(
            5,
            "native-fl-copy",
            IconName::FolderCopy,
            "复制到...",
            "",
            caps.selected && caps.can_mutate,
            false,
        ),
        row(
            9,
            "native-fl-permissions",
            IconName::Settings,
            "Change permissions...",
            "",
            caps.selected && caps.can_mutate,
            false,
        ),
        row(
            6,
            "native-fl-home",
            IconName::Home,
            "主文件夹",
            "",
            caps.has_home,
            true,
        ),
        row(
            7,
            "native-fl-path",
            IconName::Copy,
            "复制文件夹路径",
            "",
            true,
            false,
        ),
        row(
            8,
            "native-fl-hidden",
            IconName::Eye,
            "显示隐藏文件",
            "",
            true,
            true,
        ),
    ]
}

/// What a transport can do for a row, used to enable the shared menu items.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct FilerRowMenuCaps {
    pub selected: bool,
    /// Delete/move/copy are available.
    pub can_mutate: bool,
    /// Rename is available.
    pub can_rename: bool,
    /// Creating a folder is available.
    pub can_create_folder: bool,
    /// Entries can be copied to the local filesystem (SFTP download).
    pub can_download: bool,
    /// Files can be copied from the local filesystem into this listing (SFTP
    /// upload). A local listing already is the local filesystem.
    pub can_upload: bool,
    pub has_home: bool,
}

/// Width shared by both Filer menus, so the "More file options" menu and the
/// row context menu are visually identical.
pub(crate) const FILER_MENU_WIDTH: f32 = 216.0;

/// One visible row, normalised from either listing.
///
/// Sources fill only raw values; every label shown on screen (kind, size,
/// permissions, timestamps, selection, footer) is produced here so both
/// transports render through identical formatting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FilerRow {
    /// Selection identity: a local path string or a remote entry name.
    pub key: String,
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_hidden: bool,
    pub modified_epoch_secs: i64,
    pub size_bytes: Option<u64>,
    pub permissions: String,
    pub owner: String,
    pub group: String,
    /// File name used to classify the Type column for non-directories.
    pub extension_name: String,
}

impl FilerRow {
    /// Type column text.
    pub(crate) fn kind_label(&self) -> String {
        if self.is_dir {
            return tr(if self.is_symlink {
                "Symbolic link"
            } else {
                "Directory"
            })
            .to_owned();
        }
        if self.is_symlink {
            return tr("Symbolic link").to_owned();
        }
        if self.extension_name.is_empty() {
            return tr("Regular file").to_owned();
        }
        localized_filer_type(&metroterm_filer::classify_file_name_zh(
            &self.extension_name,
        ))
    }

    /// Size column text; directories are blank, matching the local listing.
    pub(crate) fn size_label(&self) -> String {
        if self.is_dir {
            return String::new();
        }
        self.size_bytes
            .map_or_else(String::new, metroterm_filer::format_bytes)
    }

    /// Modified column text.
    pub(crate) fn modified_label(&self) -> String {
        modified_label_from_epoch(self.modified_epoch_secs)
    }

    /// Permissions column text, padded like the local listing.
    pub(crate) fn permissions_label(&self) -> String {
        self.permissions.clone()
    }
}

/// Read side of the Files panel. Implemented once per transport; only raw data
/// is exposed, never presentation strings. Shared state (sort, search, hidden,
/// follow) is read from `Workbench` by the panel itself.
pub(crate) trait FilerSource {
    /// Path shown in the path input.
    fn path_text(&self, wb: &Workbench) -> String;
    /// Visible rows, already filtered and sorted.
    fn rows(&self, wb: &Workbench) -> Vec<FilerRow>;
    /// Keys currently selected.
    fn selected(&self, wb: &Workbench) -> HashSet<String>;
    fn sort(&self, wb: &Workbench) -> (FilerSortBy, bool);
    /// Short transport status for the footer (transfer progress, failures).
    fn status_note(&self, wb: &Workbench) -> Option<String> {
        let _ = wb;
        None
    }
}

/// Transport primitives used by the shared Files panel. Each transport is one
/// zero-sized type; all shared behaviour lives in `Workbench::apply_filer_action`.
pub(crate) trait FilerBackend {
    /// Enter a directory (or open a row).
    fn open_dir(&self, wb: &mut Workbench, key: &str, cx: &mut Context<Workbench>);
    /// Navigate to an absolute path.
    fn navigate(&self, wb: &mut Workbench, path: &str, cx: &mut Context<Workbench>);
    fn up(&self, wb: &mut Workbench, cx: &mut Context<Workbench>);
    fn back(&self, wb: &mut Workbench);
    fn refresh(&self, wb: &mut Workbench, cx: &mut Context<Workbench>);
    fn select(&self, wb: &mut Workbench, key: &str, control: bool, shift: bool);
    fn cycle_sort(&self, wb: &mut Workbench, column: FilerSortBy);
    fn context(
        &self,
        wb: &mut Workbench,
        key: &str,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    );
    fn drop_paths(
        &self,
        wb: &mut Workbench,
        paths: Vec<std::path::PathBuf>,
        cx: &mut Context<Workbench>,
    ) {
        let _ = (wb, paths, cx);
    }
    /// Whether "follow terminal folder" applies (local listings only; an SFTP
    /// browser is not the terminal's own directory view).
    fn supports_terminal_follow(&self) -> bool;
    /// Paths the "send to terminal" action pastes, as text. Local listings
    /// return local paths, SFTP listings remote paths. Empty means nothing.
    fn send_paths(&self, wb: &Workbench) -> Vec<String> {
        let _ = wb;
        Vec::new()
    }
    /// Directory the "go to terminal folder" action navigates to. Local
    /// listings use the shell's live directory; SFTP cannot observe the remote
    /// shell's cwd, so it returns the server login directory.
    fn terminal_folder(&self, wb: &Workbench, cx: &App) -> Option<String> {
        let _ = (wb, cx);
        None
    }
    /// Whether external drops are accepted (SFTP uploads them).
    fn accepts_drops(&self) -> bool {
        false
    }
    /// Items of the "More file options" menu.
    fn more_rows(&self, wb: &Workbench) -> Vec<FilerMenuRow>;
    /// Execute a "More file options" item.
    fn more_action(
        &self,
        wb: &mut Workbench,
        action: usize,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    );
    /// Items of the row context menu.
    fn row_menu(&self, wb: &Workbench, target: &std::path::Path) -> Vec<FilerMenuRow>;
    /// Execute a row context menu item.
    fn row_action(
        &self,
        wb: &mut Workbench,
        action: usize,
        target: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    );
}

/// One item of the "More file options" menu.
#[derive(Clone, Copy)]
pub(crate) struct FilerMenuRow {
    pub action: usize,
    pub id: &'static str,
    pub icon: IconName,
    pub label: &'static str,
    pub hint: &'static str,
    pub enabled: bool,
    /// Draw a separator above this row.
    pub separator_before: bool,
}

/// Write side of the Files panel, expressed as data so the panel never knows
/// which transport it is driving. `Workbench::apply_filer_action` routes each
/// action to the local or the SFTP implementation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FilerAction {
    Open {
        key: String,
        name: String,
        is_dir: bool,
    },
    Select {
        key: String,
        name: String,
        control: bool,
        shift: bool,
    },
    Context {
        key: String,
        position: Point<Pixels>,
    },
    NavigateUp,
    NavigateBack,
    Refresh,
    Sort(FilerSortBy),
    ResetColumn(usize),
    OpenSearch,
    FocusSearch,
    CloseSearch,
    ToggleFollowTerminal,
    SendSelectedPath,
    GoToTerminalFolder,
    DropPaths(Vec<std::path::PathBuf>),
}

impl Workbench {
    /// Render the Files panel for the active transport.
    pub(in crate::shell) fn render_filer_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        self.render_filer_source(self.filer_source(), cx)
    }

    /// The single Files panel implementation. Rendering never inspects the
    /// transport: everything comes from `source`, and every interaction goes
    /// through `FilerAction`.
    pub(in crate::shell) fn render_filer_source(
        &self,
        source: &dyn FilerSource,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;
        let accent = self.active_accent();
        let rows = source.rows(self);
        let selected = source.selected(self);
        let path_text = source.path_text(self);
        let is_path_focused = self.active_input == ActiveTextInput::FilerPath;
        let is_search_focused = self.active_input == ActiveTextInput::FilerSearch;
        let (sort_by, sort_asc) = source.sort(self);
        let col_widths = self.filer.column_widths;
        let table_min_w = self.filer.total_columns_width();
        let filer_more_probe = self.filer_more_bounds.clone();
        let h_scroll_for_wheel = self.scroll_filer_h.clone();
        let v_scroll_for_head = self.scroll_filer_v.clone();
        let show_hidden = self.filer.show_hidden;
        let mut footer_summary = filer_footer_summary(&rows, &selected, show_hidden);
        if let Some(note) = source.status_note(self) {
            footer_summary.push_str("  ·  ");
            footer_summary.push_str(&note);
        }
        let search_open = self.filer.search_open;
        let search_query = self.filer.search_query.clone();
        let follow_terminal = self.filer.follow_terminal;
        let accepts_drops = self.filer_backend().accepts_drops();

        div()
            .id("filer-focus-region")
            .key_context("Filer")
            .track_focus(&self.filer_focus_handle)
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| {
                window.focus(&this.filer_focus_handle, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleFilerSearch, window, cx| {
                this.apply_filer_action_with_window(FilerAction::OpenSearch, window, cx);
                cx.stop_propagation();
            }))
            .when(accepts_drops, |el| {
                el.on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                    this.apply_filer_action(
                        FilerAction::DropPaths(paths.paths().to_vec()),
                        cx,
                    );
                }))
            })
            .flex_1()
            .w_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                // Path input + [Up] [History] [Refresh] [Kebab]
                div()
                    .h(px(34.0))
                    .px(px(6.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .border_b_1()
                    .border_color(to_hsla(ui.line_soft))
                    .child(
                        div()
                            .id("filer-path-input")
                            .relative()
                            .when(is_path_focused, |el| {
                                el.child(ime::anchor(cx.entity(), self.filer_focus_handle.clone()))
                            })
                            .mr(px(2.0))
                            .flex_1()
                            .h(px(26.0))
                            .px(px(METRO_INPUT_INSET))
                            .bg(to_hsla(ui.control_bg))
                            .border_1()
                            .border_color(if is_path_focused {
                                to_hsla(ui.control_focus)
                            } else {
                                to_hsla(ui.control_line)
                            })
                            .hover(|s| {
                                s.border_color(to_hsla(ui.control_focus))
                                    .bg(to_hsla(ui.control_hover))
                            })
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .text_size(px(m.ui_font_size))
                            .text_color(to_hsla(ui.ink))
                            .cursor_text()
                            .on_click(cx.listener(|this, _, window, cx| {
                                window.focus(&this.filer_focus_handle, cx);
                                this.commit_number_edit(cx);
                                this.active_input = ActiveTextInput::FilerPath;
                                this.edit_field = ActiveTextInput::None;
                                this.input_caret_on = true;
                                cx.notify();
                            }))
                            .child(self.interactive_edit_value(
                                ActiveTextInput::FilerPath,
                                path_text.clone(),
                                0,
                                self.edit_value_view(ActiveTextInput::FilerPath, &path_text, &path_text),
                                cx.entity(),
                                self.filer_focus_handle.clone(),
                            )),
                    )
                    .child(
                        create_icon_button(
                            "filer-up",
                            IconName::ArrowUp,
                            15.0,
                            25.0,
                            25.0,
                            to_hsla(ui.muted),
                            to_hsla(ui.hover),
                            tr("Go to parent folder"),
                            ui,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.apply_filer_action(FilerAction::NavigateUp, cx)
                        })),
                    )
                    .child(
                        create_icon_button(
                            "filer-history",
                            IconName::History,
                            15.0,
                            25.0,
                            25.0,
                            to_hsla(ui.muted),
                            to_hsla(ui.hover),
                            tr("Back to previous folder"),
                            ui,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.apply_filer_action(FilerAction::NavigateBack, cx);
                            cx.notify();
                        })),
                    )
                    .child(
                        create_icon_button(
                            "filer-refresh",
                            IconName::Refresh,
                            15.0,
                            25.0,
                            25.0,
                            to_hsla(ui.muted),
                            to_hsla(ui.hover),
                            tr("Refresh folder"),
                            ui,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.apply_filer_action(FilerAction::Refresh, cx);
                            cx.notify();
                        })),
                    )
                    .child(
                        with_metro_tooltip(
                            div()
                                .id("filer-more-hidden")
                                .relative()
                                .w(px(25.0))
                                .h(px(25.0))
                                .bg(if self.active_popover == Some(FloatingPopover::FilerMore) {
                                    to_hsla(ui.active)
                                } else {
                                    gpui::transparent_black()
                                })
                                .hover(|s| s.bg(to_hsla(ui.hover)))
                                .active(|s| s.bg(to_hsla(ui.active)))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_popover(FloatingPopover::FilerMore);
                                    this.show_workbench_popup(FloatingPopover::FilerMore, window, cx);
                                    cx.notify();
                                }))
                                .child(
                                    canvas(
                                        move |bounds, _window, _cx| {
                                            filer_more_probe.set(Some(bounds));
                                        },
                                        |_bounds, (), _window, _cx| {},
                                    )
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size_full(),
                                )
                                .child(create_icon(
                                    IconName::Kebab,
                                    16.0,
                                    if self.active_popover == Some(FloatingPopover::FilerMore)
                                        || show_hidden
                                    {
                                        to_hsla(accent)
                                    } else {
                                        to_hsla(ui.muted)
                                    },
                                )),
                            tr("More file options"),
                            ui,
                        ),
                    ),
            )
            .when(search_open, |el| {
                let search_text = if search_query.is_empty() && !is_search_focused {
                    tr("Search in this folder…").to_owned()
                } else {
                    search_query.clone()
                };
                el.child(
                    div()
                        .h(px(34.0))
                        .px(px(6.0))
                        .flex_shrink_0()
                        .border_b_1()
                        .border_color(to_hsla(ui.line_soft))
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .id("filer-search-input")
                                .relative()
                                .when(is_search_focused, |el| {
                                    el.child(ime::anchor(cx.entity(), self.filer_focus_handle.clone()))
                                })
                                .flex_1()
                                .h(px(26.0))
                                .px(px(METRO_INPUT_INSET))
                                .bg(to_hsla(ui.filter_bg))
                                .border_1()
                                .border_color(if is_search_focused {
                                    to_hsla(ui.control_focus)
                                } else {
                                    to_hsla(ui.filter_line)
                                })
                                .when(self.layout.theme_mode == MetroThemeMode::Dark, |el| {
                                    el.hover(|s| {
                                        s.border_color(to_hsla(ui.control_focus))
                                            .bg(to_hsla(ui.control_hover))
                                    })
                                })
                                .flex()
                                .items_center()
                                .gap(px(METRO_INPUT_ICON_GAP))
                                .cursor_text()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.apply_filer_action_with_window(
                                        FilerAction::FocusSearch,
                                        window,
                                        cx,
                                    );
                                }))
                                .child(create_icon(IconName::Search, 14.0, to_hsla(ui.muted)))
                                .child(
                                    div()
                                        .flex_1()
                                        .h_full()
                                        .flex()
                                        .items_center()
                                        .text_size(px(m.ui_font_size))
                                        .text_color(to_hsla(ui.ink))
                                        .child(self.interactive_edit_value(
                                            ActiveTextInput::FilerSearch,
                                            search_query.clone(),
                                            0,
                                            self.edit_value_view(
                                                ActiveTextInput::FilerSearch,
                                                &search_query,
                                                &search_text,
                                            ),
                                            cx.entity(),
                                            self.filer_focus_handle.clone(),
                                        )),
                                ),
                        )
                        .child(
                            create_icon_button(
                                "filer-search-close",
                                IconName::Close,
                                13.5,
                                23.0,
                                23.0,
                                to_hsla(ui.muted),
                                to_hsla(ui.hover),
                                tr("Close folder search"),
                                ui,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.apply_filer_action(FilerAction::CloseSearch, cx);
                                cx.notify();
                            })),
                        ),
                )
            })
            .child(
                // 7-column table: sticky header + independently scrolling rows.
                div()
                    .relative()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("filer-h-scroll")
                            .size_full()
                            .overflow_x_scroll()
                            .restrict_scroll_to_axis()
                            .track_scroll(&self.scroll_filer_h)
                            .on_scroll(cx.listener(move |_, ev: &ScrollEvent, _, cx| {
                                if ev.modifiers.shift {
                                    let dy = match ev.delta {
                                        ScrollDelta::Lines(pt) => pt.y * 28.0,
                                        ScrollDelta::Pixels(pt) => pt.y / px(1.0),
                                    };
                                    if dy.abs() > 0.1 {
                                        let cur = h_scroll_for_wheel.offset();
                                        let max_x = h_scroll_for_wheel.max_offset().x / px(1.0);
                                        let next_x = ((cur.x / px(1.0)) + dy).clamp(-max_x, 0.0);
                                        h_scroll_for_wheel.set_offset(point(px(next_x), cur.y));
                                    }
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .min_w_full()
                                    .w(px(table_min_w))
                                    .h_full()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .h(px(25.0))
                                            .w_full()
                                            .px(px(8.0))
                                            .flex_shrink_0()
                                            .bg(to_hsla(ui.pane_title_bg))
                                            .border_b_1()
                                            .border_color(to_hsla(ui.line_soft))
                                            .flex()
                                            .items_center()
                                            .gap(px(FILER_COLUMN_GAP_PX))
                                            .on_scroll(cx.listener(
                                                move |_, ev: &ScrollEvent, _, cx| {
                                                    if !ev.modifiers.shift {
                                                        cx.stop_propagation();
                                                        Self::apply_vertical_wheel_to_handle(
                                                            &v_scroll_for_head,
                                                            ev,
                                                        );
                                                        cx.notify();
                                                    }
                                                },
                                            ))
                                            .children(FilerSortBy::ALL.into_iter().map(|col| {
                                                let col_idx = col.col_index();
                                                let col_w = col_widths[col_idx];
                                                let is_sorted = sort_by == col;
                                                let right_align = col.is_right_aligned();
                                                let is_resizer_active = self.hovered_filer_resizer
                                                    == Some(col_idx)
                                                    || matches!(
                                                        self.drag_target,
                                                        Some(DragTarget::FilerColumnResize {
                                                            col_idx: c,
                                                            ..
                                                        }) if c == col_idx
                                                    );
                                                div()
                                                    .relative()
                                                    .w(px(col_w))
                                                    .h_full()
                                                    .flex_shrink_0()
                                                    .child(
                                                        with_metro_tooltip(
                                                            div()
                                                                .id(("filer-th", col_idx))
                                                                .size_full()
                                                                .pr(px(2.0))
                                                                .overflow_hidden()
                                                                .flex()
                                                                .items_center()
                                                                .when(right_align, |e| e.justify_end())
                                                                .when(!right_align, |e| e.justify_between())
                                                                .gap(px(4.0))
                                                                .hover(|s| s.text_color(to_hsla(ui.ink)))
                                                                .cursor_pointer()
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.apply_filer_action(
                                                                            FilerAction::Sort(col),
                                                                            cx,
                                                                        );
                                                                        cx.notify();
                                                                    },
                                                                ))
                                                                .child(
                                                                    div()
                                                                        .overflow_hidden()
                                                                        .whitespace_nowrap()
                                                                        .text_size(px(m.ui_font_size))
                                                                        .text_color(if is_sorted {
                                                                            to_hsla(ui.ink)
                                                                        } else {
                                                                            to_hsla(ui.filer_head_ink)
                                                                        })
                                                                        .child(tr_legacy(col.label_zh())),
                                                                )
                                                                .when(is_sorted, |e| {
                                                                    e.child(
                                                                        div()
                                                                            .flex_shrink_0()
                                                                            .flex()
                                                                            .items_center()
                                                                            .child(create_icon(
                                                                                if sort_asc {
                                                                                    IconName::ChevronUp
                                                                                } else {
                                                                                    IconName::ChevronDown
                                                                                },
                                                                                12.0,
                                                                                to_hsla(ui.filer_head_ink)
                                                                                    .opacity(0.68),
                                                                            )),
                                                                    )
                                                                }),
                                                            tr("Sort by {column}")
                                                                .replace("{column}", filer_column_label(col)),
                                                            ui,
                                                        ),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(("filer-col-resizer", col_idx))
                                                            .absolute()
                                                            .top_0()
                                                            .bottom_0()
                                                            .left(px(col_w + 1.5))
                                                            .w(px(9.0))
                                                            .cursor_ew_resize()
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .on_hover(cx.listener(
                                                                move |this, hovered: &bool, _, cx| {
                                                                    let next = if *hovered {
                                                                        Some(col_idx)
                                                                    } else {
                                                                        None
                                                                    };
                                                                    if this.hovered_filer_resizer != next {
                                                                        this.hovered_filer_resizer = next;
                                                                        cx.notify();
                                                                    }
                                                                },
                                                            ))
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                cx.listener(
                                                                    move |this,
                                                                          ev: &MouseDownEvent,
                                                                          _,
                                                                          cx| {
                                                                        cx.stop_propagation();
                                                                        if ev.click_count >= 2 {
                                                                            this.apply_filer_action(
                                                                                FilerAction::ResetColumn(col_idx),
                                                                                cx,
                                                                            );
                                                                            this.drag_target = None;
                                                                        } else {
                                                                            this.drag_target = Some(
                                                                                DragTarget::FilerColumnResize {
                                                                                    col_idx,
                                                                                    start_x: ev.position.x
                                                                                        / px(1.0),
                                                                                    start_width: col_w,
                                                                                },
                                                                            );
                                                                        }
                                                                        cx.notify();
                                                                    },
                                                                ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .w(px(1.0))
                                                                    .h(px(if is_resizer_active {
                                                                        25.0
                                                                    } else {
                                                                        15.0
                                                                    }))
                                                                    .bg(if is_resizer_active {
                                                                        to_hsla(ui.muted)
                                                                    } else {
                                                                        to_hsla(ui.line)
                                                                    }),
                                                            ),
                                                    )
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id("filer-entries-scroll")
                                            .flex_1()
                                            .w_full()
                                            .pb(px(10.0))
                                            .overflow_y_scroll()
                                            .restrict_scroll_to_axis()
                                            .track_scroll(&self.scroll_filer_v)
                                            .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| {
                                                cx.notify();
                                            }))
                                            .flex()
                                            .flex_col()
                                            .children(rows.into_iter().enumerate().map(|(idx, row)| {
                                                self.render_filer_row(idx, row, &selected, &col_widths, cx)
                                            })),
                                    ),
                            ),
                    )
                    .child(self.render_metro_v_scrollbar(
                        ScrollbarId::FilerVertical,
                        25.0,
                        10.0,
                        cx,
                    ))
                    .child(self.render_metro_h_scrollbar(
                        ScrollbarId::FilerHorizontal,
                        0.0,
                        10.0,
                        cx,
                    )),
            )
            .child(
                // Footer: summary + [PathToTerminal] [TerminalFolder] [Follow]
                div()
                    .h(px(27.0))
                    .pl(px(8.0))
                    .pr(px(4.0))
                    .flex_shrink_0()
                    .bg(to_hsla(ui.panel))
                    .border_t_1()
                    .border_color(to_hsla(ui.line))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(m.ui_font_size))
                            .text_color(to_hsla(ui.muted))
                            .child(footer_summary),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(
                                create_icon_button(
                                    "filer-path-to-term",
                                    IconName::PathToTerminal,
                                    15.5,
                                    24.0,
                                    24.0,
                                    to_hsla(ui.muted),
                                    to_hsla(ui.hover),
                                    tr("Send selected path to terminal"),
                                    ui,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.apply_filer_action(FilerAction::SendSelectedPath, cx)
                                })),
                            )
                            .child(
                                create_icon_button(
                                    "filer-term-folder",
                                    IconName::TerminalFolder,
                                    15.5,
                                    24.0,
                                    24.0,
                                    to_hsla(ui.muted),
                                    to_hsla(ui.hover),
                                    tr("Go to terminal folder"),
                                    ui,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.apply_filer_action(FilerAction::GoToTerminalFolder, cx)
                                })),
                            )
                            .child(
                                create_icon_button(
                                    "filer-follow-term",
                                    IconName::Follow,
                                    15.5,
                                    24.0,
                                    24.0,
                                    if follow_terminal {
                                        to_hsla(ui.ink)
                                    } else {
                                        to_hsla(ui.muted)
                                    },
                                    to_hsla(ui.hover),
                                    tr(if follow_terminal {
                                        "Follow terminal folder: on"
                                    } else {
                                        "Follow terminal folder: off"
                                    }),
                                    ui,
                                )
                                .when(follow_terminal, |el| el.bg(to_hsla(ui.active)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.apply_filer_action(
                                        FilerAction::ToggleFollowTerminal,
                                        cx,
                                    );
                                    cx.notify();
                                })),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// One row of the shared 7-column table.
    fn render_filer_row(
        &self,
        idx: usize,
        row: FilerRow,
        selected: &HashSet<String>,
        col_widths: &[f32; 7],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;
        let is_selected = selected.contains(&row.key);
        let (icon_name, icon_col) = if row.is_dir {
            (IconName::FolderFilled, ui.filer_icon_ink)
        } else {
            (IconName::File, ui.muted)
        };
        let modified = row.modified_label();
        let kind = row.kind_label();
        let size = row.size_label();
        let permissions = row.permissions_label();
        let tip = vec![
            (tr("Name").into(), row.name.clone()),
            (tr("Modified").into(), modified.clone()),
            (tr("Type").into(), kind.clone()),
            (
                tr("Size").into(),
                if row.is_dir {
                    "—".into()
                } else {
                    size.clone()
                },
            ),
            (tr("Permissions").into(), permissions.clone()),
            (tr("Owner").into(), row.owner.clone()),
            (tr("Group").into(), row.group.clone()),
        ];
        let cell = |w: f32, txt: String, right: bool, col_hsla: Hsla| {
            div()
                .w(px(w))
                .h_full()
                .flex_shrink_0()
                .overflow_hidden()
                .flex()
                .items_center()
                .when(right, |e| e.justify_end())
                .whitespace_nowrap()
                .text_size(px(m.ui_font_size))
                .text_color(col_hsla)
                .child(txt)
        };
        let row_for_left = row.clone();
        let row_for_right = row.clone();
        with_metro_table_tooltip(
            div()
                .id(("filer-row", idx))
                .w_full()
                .h(px(25.0))
                .px(px(8.0))
                .flex_shrink_0()
                .bg(if is_selected {
                    to_hsla(ui.filer_selected_bg)
                } else {
                    gpui::transparent_black()
                })
                .hover(|s| {
                    s.bg(if is_selected {
                        to_hsla(ui.filer_selected_bg)
                    } else {
                        to_hsla(ui.hover)
                    })
                })
                .when(row.is_hidden, |e| e.opacity(0.62))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(FILER_COLUMN_GAP_PX))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        window.focus(&this.filer_focus_handle, cx);
                        this.commit_number_edit(cx);
                        this.active_input = ActiveTextInput::None;
                        if ev.click_count >= 2 && row_for_left.is_dir {
                            this.apply_filer_action(
                                FilerAction::Open {
                                    key: row_for_left.key.clone(),
                                    name: row_for_left.name.clone(),
                                    is_dir: row_for_left.is_dir,
                                },
                                cx,
                            );
                        } else {
                            this.apply_filer_action(
                                FilerAction::Select {
                                    key: row_for_left.key.clone(),
                                    name: row_for_left.name.clone(),
                                    control: ev.modifiers.control || ev.modifiers.platform,
                                    shift: ev.modifiers.shift,
                                },
                                cx,
                            );
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        this.apply_filer_action_with_window(
                            FilerAction::Context {
                                key: row_for_right.key.clone(),
                                position: ev.position,
                            },
                            window,
                            cx,
                        );
                    }),
                )
                .child(
                    div()
                        .w(px(col_widths[0]))
                        .h_full()
                        .flex_shrink_0()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            div()
                                .relative()
                                .w(px(18.0))
                                .h(px(18.0))
                                .flex_shrink_0()
                                .child(create_icon(icon_name, 18.0, to_hsla(icon_col)))
                                .when(row.is_symlink, |el| {
                                    el.child(
                                        div()
                                            .absolute()
                                            .right_0()
                                            .bottom_0()
                                            .size(px(11.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(create_icon(
                                                IconName::Link,
                                                11.0,
                                                to_hsla(ui.link),
                                            )),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(m.ui_font_size))
                                .text_color(to_hsla(if is_selected { ui.ink } else { ui.row_ink }))
                                .child(row.name),
                        ),
                )
                .child(cell(col_widths[1], modified, true, to_hsla(ui.muted)))
                .child(cell(col_widths[2], kind, false, to_hsla(ui.muted)))
                .child(cell(col_widths[3], size, true, to_hsla(ui.muted)))
                .child(cell(col_widths[4], permissions, false, to_hsla(ui.muted)))
                .child(cell(col_widths[5], row.owner, false, to_hsla(ui.muted)))
                .child(cell(col_widths[6], row.group, false, to_hsla(ui.muted))),
            tip,
            ui,
        )
        .into_any_element()
    }

    /// Which transport's Files panel is active. SSH profiles that disabled the
    /// SFTP browser fall back to the "remote file access is unavailable" view.
    pub(in crate::shell) fn filer_is_remote(&self) -> bool {
        self.tabs.get(self.active_tab_idx).is_some_and(|tab| {
            tab.profile.transport == TransportKind::Ssh && tab.profile.sftp_enabled
        })
    }
}

/// Quote path texts for the terminal, one argument each. Remote paths are not
/// local filesystem paths, so this validates text instead of `Path::is_absolute`.
pub(crate) fn quote_filer_paths(paths: &[String], windows_target: bool) -> Option<String> {
    if paths.is_empty() || paths.len() > 250 {
        return None;
    }
    let mut out = String::new();
    for path in paths {
        if path.is_empty() || path.chars().any(char::is_control) {
            return None;
        }
        if windows_target && path.chars().any(|c| matches!(c, '%' | '!' | '^' | '"')) {
            return None;
        }
        let quoted = metroterm_sender::shell_quote_path(path, windows_target);
        // Session input reserves at most 64 KiB.
        if out.len().saturating_add(quoted.len()).saturating_add(1) > 64 * 1024 {
            return None;
        }
        out.push_str(&quoted);
        out.push(' ');
    }
    Some(out)
}

/// Footer summary for both transports, computed from the rows the panel already
/// has so the local and SFTP listings word it identically.
pub(crate) fn filer_footer_summary(
    rows: &[FilerRow],
    selected: &HashSet<String>,
    show_hidden: bool,
) -> String {
    let english = metroterm_i18n::language() == Language::English;
    if selected.len() > 1 {
        return if english {
            format!("{} items selected", selected.len())
        } else {
            format!("已选择 {} 项", selected.len())
        };
    }
    if let Some(row) = rows.iter().find(|row| selected.contains(&row.key)) {
        let detail = if row.is_dir {
            row.kind_label()
        } else {
            row.size_label()
        };
        return format!("{}  ·  {}", row.name, detail);
    }
    let size: u64 = rows
        .iter()
        .filter(|row| !row.is_dir)
        .map(|row| row.size_bytes.unwrap_or(0))
        .sum();
    let hidden = rows.iter().filter(|row| row.is_hidden).count();
    let mut parts = vec![if english {
        format!("{} items", rows.len())
    } else {
        format!("{} 项", rows.len())
    }];
    if size > 0 {
        parts.push(metroterm_filer::format_bytes(size));
    }
    if !show_hidden && hidden > 0 {
        parts.push(if english {
            format!("· {hidden} hidden")
        } else {
            format!("· {hidden} 隐藏")
        });
    }
    parts.join("  ")
}

pub(crate) use metroterm_filer::{modified_label_from_epoch, permissions_from_mode};

impl Workbench {
    /// The transport backend for the active tab. This is the only place the
    /// panel picks an implementation.
    fn filer_source(&self) -> &'static dyn FilerSource {
        if self.filer_is_remote() {
            &crate::shell::remote_filer::RemoteFiler
        } else {
            &crate::shell::local_filer::LocalFiler
        }
    }

    fn filer_backend(&self) -> &'static dyn FilerBackend {
        if self.filer_is_remote() {
            &crate::shell::remote_filer::RemoteFiler
        } else {
            &crate::shell::local_filer::LocalFiler
        }
    }

    /// Run a Files-panel action. Written once; the backend supplies only the
    /// transport primitives.
    pub(in crate::shell) fn apply_filer_action(
        &mut self,
        action: FilerAction,
        cx: &mut Context<Self>,
    ) {
        let backend = self.filer_backend();
        match action {
            FilerAction::Open { key, is_dir, .. } => {
                if is_dir {
                    backend.open_dir(self, &key, cx);
                }
            }
            FilerAction::Select {
                key,
                control,
                shift,
                ..
            } => backend.select(self, &key, control, shift),
            // Context menus are opened with the window, in `apply_filer_action_with_window`.
            FilerAction::Context { .. } => {}
            FilerAction::NavigateUp => backend.up(self, cx),
            FilerAction::NavigateBack => backend.back(self),
            FilerAction::Refresh => backend.refresh(self, cx),
            FilerAction::Sort(column) => backend.cycle_sort(self, column),
            FilerAction::ResetColumn(column) => self.filer.reset_column_width(column),
            FilerAction::OpenSearch => self.filer.search_open = true,
            FilerAction::FocusSearch => {
                self.active_input = ActiveTextInput::FilerSearch;
                self.edit_field = ActiveTextInput::None;
                self.input_caret_on = true;
            }
            FilerAction::CloseSearch => {
                self.filer.search_open = false;
                self.filer.search_query.clear();
                if self.active_input == ActiveTextInput::FilerSearch {
                    self.active_input = ActiveTextInput::None;
                }
            }
            FilerAction::ToggleFollowTerminal => {
                if !backend.supports_terminal_follow() {
                    return;
                }
                self.filer.follow_terminal = !self.filer.follow_terminal;
                if self.filer.follow_terminal {
                    // Turning follow on jumps to the terminal directory now, so
                    // the panel never sits somewhere the terminal is not.
                    if let Some((id, cwd)) = self.active_terminal_cwd_with_id(cx) {
                        self.terminal_cwds.baseline(id, cwd.clone());
                        if cwd != self.filer.current_dir {
                            backend.navigate(self, &cwd.display().to_string(), cx);
                        }
                    }
                    self.status_message = tr("Follow terminal folder: on").to_owned();
                } else {
                    self.status_message = tr("Follow terminal folder: off").to_owned();
                }
            }
            // Both actions address the terminal, which exists for every
            // transport; only the path source differs.
            FilerAction::SendSelectedPath => self.filer_send_selected_path(cx),
            FilerAction::GoToTerminalFolder => self.filer_go_to_terminal_folder(cx),
            FilerAction::DropPaths(paths) => backend.drop_paths(self, paths, cx),
        }
        // Every action can change the listing, the footer summary or the status
        // line, so always repaint; callers otherwise look like no-ops.
        cx.notify();
    }

    /// Actions that need the window (opening the native context menu, focusing
    /// the search field).
    pub(in crate::shell) fn apply_filer_action_with_window(
        &mut self,
        action: FilerAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            FilerAction::OpenSearch => {
                self.filer.search_open = true;
                if self.filer_backend().supports_terminal_follow() {
                    self.open_filer_search(window, cx);
                } else {
                    self.apply_filer_action_with_window(FilerAction::FocusSearch, window, cx);
                }
            }
            FilerAction::FocusSearch => {
                window.focus(&self.filer_focus_handle, cx);
                self.commit_number_edit(cx);
                self.apply_filer_action(FilerAction::FocusSearch, cx);
                cx.notify();
            }
            FilerAction::Context { key, position } => self
                .filer_backend()
                .context(self, &key, position, window, cx),
            other => self.apply_filer_action(other, cx),
        }
    }

    /// Send the selected path(s) (or the current folder) to the active terminal.
    /// The backend decides which paths the listing can offer: local paths for a
    /// local tab, remote paths for an SFTP tab.
    fn filer_send_selected_path(&mut self, cx: &mut Context<Self>) {
        let targets = self.filer_backend().send_paths(self);
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            return;
        };
        let session = &tab.primary_view.read(cx).session;
        let windows_target =
            cfg!(windows) && session.profile.transport == metroterm_session::TransportKind::Local;
        match quote_filer_paths(&targets, windows_target) {
            Some(text) if session.is_alive() => {
                session.send_paste(text);
                self.status_message = tr("File path sent to terminal").to_owned();
            }
            _ => self.status_message = tr("File paths were not sent").to_owned(),
        }
    }

    /// Jump to the terminal's current directory. SSH sessions report it through
    /// OSC 7, so this works for SFTP listings too.
    fn filer_go_to_terminal_folder(&mut self, cx: &mut Context<Self>) {
        match self.filer_backend().terminal_folder(self, cx) {
            Some(path) => {
                self.filer_backend().navigate(self, &path, cx);
                self.status_message = format!("{}: {}", tr("Terminal folder"), path);
                // An SFTP jump is asynchronous; a failure arrives as a listing
                // error, which the footer already shows via `status_note`.
            }
            None => {
                self.status_message =
                    tr("The terminal has not reported its folder yet.").to_owned();
            }
        }
    }
}

impl Workbench {
    /// Whether the open row menu still refers to the visible selection. Local
    /// rows also require the local operation lease to still permit the tab.
    pub(in crate::shell) fn filer_row_context_is_valid(
        &self,
        target: &std::path::Path,
        directory: &std::path::Path,
        lease: Option<&LocalFilerOperationLease>,
    ) -> bool {
        let row_present = self
            .filer_view_rows()
            .iter()
            .any(|row| row.key == target.to_string_lossy());
        if !row_present {
            return false;
        }
        // Remote listings have no local lease and no local directory.
        if !self.filer_backend().supports_terminal_follow() {
            return true;
        }
        lease.is_some_and(|lease| {
            lease.permits(self.local_filer_allowed(), self.current_filer_tab())
        }) && self.filer.current_dir == directory
    }

    /// Rows of the active listing, using the same source the panel draws.
    fn filer_view_rows(&self) -> Vec<FilerRow> {
        self.filer_source().rows(self)
    }

    pub(in crate::shell) fn filer_row_is_dir(&self, target: &std::path::Path) -> bool {
        let key = target.to_string_lossy();
        self.filer_view_rows()
            .iter()
            .find(|row| row.key == key)
            .is_some_and(|row| row.is_dir)
    }

    /// Row menu items for the active transport.
    pub(in crate::shell) fn filer_row_context_rows(
        &self,
        target: &std::path::Path,
    ) -> Vec<FilerMenuRow> {
        self.filer_backend().row_menu(self, target)
    }

    /// Run a row menu item for the active transport.
    pub(in crate::shell) fn handle_filer_row_context_action(
        &mut self,
        action: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((target, directory, lease)) = self.filer_row_context.clone() else {
            return;
        };
        self.close_popovers();
        if !self.filer_row_context_is_valid(&target, &directory, lease.as_ref()) {
            return;
        }
        self.filer_backend()
            .row_action(self, action, &target, window, cx);
        cx.notify();
    }
}

impl Workbench {}

impl Workbench {
    /// Keys of the current selection, from the active transport.
    pub(in crate::shell) fn filer_selected_keys(&self) -> HashSet<String> {
        self.filer_source().selected(self)
    }

    /// Items of the "More file options" menu for the active transport.
    pub(in crate::shell) fn filer_more_menu_rows(&self) -> Vec<FilerMenuRow> {
        self.filer_backend().more_rows(self)
    }

    /// Run a "More file options" item for the active transport.
    pub(in crate::shell) fn handle_filer_more_action(
        &mut self,
        action: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.filer_backend().more_action(self, action, window, cx);
        cx.notify();
    }
}
