//! Files panel view: shared row/menu definitions, GPUI rendering, popovers and
//! the file-operation dialog.
use crate::Panel;
use crate::state::{
    ColumnResizeDrag, FilerOperation, FilesField, FilesPopup, ScrollAxis, ScrollbarDrag,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnimationExt as _, AnyElement, Bounds, Context, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Point, Render, ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement, Styled,
    Window, canvas, div, fill, point, px, size,
};
use std::collections::HashSet;
use term_i18n::{Language, i18n, i18n_args};
use term_theme::UiTokens;
use term_ui::{
    EditableTextColors, IconName, MetroTableColumn, create_dialog_danger_button,
    create_dialog_embedded_titlebar, create_dialog_footer, create_dialog_padded_content,
    create_dialog_primary_button, create_dialog_secondary_button, create_floating_menu_shadows,
    create_icon, create_icon_button, create_ime_anchor, create_menu_panel, create_menu_row,
    create_menu_scroll_content, create_menu_separator, create_positioned_menu_panel,
    create_scrollbar_geometry, create_scrolling_text_hitbox, create_table_cell,
    create_table_header_cell, create_table_resizer, render_editable_text, to_hsla,
    with_metro_table_tooltip, with_metro_tooltip,
};

/// Render-time focus facts for caret and selection painting. Captured at the
/// top of `Render::render` so drawing never trusts stale active-field flags.
#[derive(Clone, Copy, Debug, Default)]
pub struct PanelFocus {
    /// The panel's focus handle currently holds window focus.
    pub focused: bool,
    /// The window is OS-active.
    pub window_active: bool,
}

impl PanelFocus {
    #[must_use]
    pub fn new(handle: &gpui::FocusHandle, window: &gpui::Window) -> Self {
        Self {
            focused: handle.is_focused(window),
            window_active: window.is_window_active(),
        }
    }
}

/// Items of the Filer row context menu. One definition for every transport;
/// capabilities decide what is enabled and which verbs apply.
#[must_use]
pub fn filer_row_menu(is_dir: bool, caps: FilerRowMenuCaps) -> Vec<FilerMenuRow> {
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
#[must_use]
pub fn filer_more_menu_base(caps: FilerRowMenuCaps) -> Vec<FilerMenuRow> {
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
            "Search...",
            "Ctrl+F",
            true,
            false,
        ),
        row(
            1,
            "native-fl-create",
            IconName::FolderPlus,
            "New folder",
            "",
            caps.can_create_folder,
            false,
        ),
        row(
            2,
            "native-fl-rename",
            IconName::Rename,
            "Rename",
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
            "Move to...",
            "",
            caps.selected && caps.can_mutate,
            false,
        ),
        row(
            5,
            "native-fl-copy",
            IconName::FolderCopy,
            "Copy to...",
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
            "Home folder",
            "",
            caps.has_home,
            true,
        ),
        row(
            7,
            "native-fl-path",
            IconName::Copy,
            "Copy folder path",
            "",
            true,
            false,
        ),
        row(
            8,
            "native-fl-hidden",
            IconName::Eye,
            "Show hidden files",
            "",
            true,
            true,
        ),
    ]
}

/// What a transport can do for a row, used to enable the shared menu items.
#[derive(Clone, Copy, Debug, Default)]
pub struct FilerRowMenuCaps {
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
pub const FILER_MENU_WIDTH: f32 = 216.0;

/// One visible row, normalised from either listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilerRow {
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
    #[must_use]
    pub fn kind_label(&self) -> String {
        if self.is_dir {
            return i18n(if self.is_symlink {
                "Symbolic link"
            } else {
                "Directory"
            })
            .to_string();
        }
        if self.is_symlink {
            return i18n("Symbolic link").to_string();
        }
        if self.extension_name.is_empty() {
            return i18n("Regular file").to_string();
        }
        localized_filer_type(&crate::domain::classify_file_name(&self.extension_name))
    }

    /// Size column text; directories are blank, matching the local listing.
    #[must_use]
    pub fn size_label(&self) -> String {
        if self.is_dir {
            return String::new();
        }
        self.size_bytes
            .map_or_else(String::new, crate::domain::format_bytes)
    }

    /// Modified column text.
    #[must_use]
    pub fn modified_label(&self) -> String {
        crate::domain::modified_label_from_epoch(self.modified_epoch_secs)
    }

    /// Permissions column text, padded like the local listing.
    #[must_use]
    pub fn permissions_label(&self) -> String {
        self.permissions.clone()
    }
}

/// One item of the "More file options" menu.
#[derive(Clone, Copy)]
pub struct FilerMenuRow {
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
/// which transport it is driving.
#[derive(Clone, Debug, PartialEq)]
pub enum FilerAction {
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
    Sort(crate::domain::FilerSortBy),
    ResetColumn(usize),
    OpenSearch,
    FocusSearch,
    CloseSearch,
    ToggleFollowTerminal,
    SendSelectedPath,
    GoToTerminalFolder,
    DropPaths(Vec<std::path::PathBuf>),
}

/// Quote path texts for the terminal, one argument each. Remote paths are not
/// local filesystem paths, so this validates text instead of `Path::is_absolute`.
#[must_use]
pub fn quote_filer_paths(paths: &[String], windows_target: bool) -> Option<String> {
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
        let quoted = term_util::shell_quote_path(path, windows_target);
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
#[must_use]
pub fn filer_footer_summary(
    rows: &[FilerRow],
    selected: &HashSet<String>,
    show_hidden: bool,
) -> String {
    let english = term_i18n::language() == Language::English;
    if selected.len() > 1 {
        return if english {
            format!("{} items selected", selected.len())
        } else {
            i18n_args(
                "{count} selected",
                &[("count", &selected.len().to_string())],
            )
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
        i18n_args("{count} items", &[("count", &rows.len().to_string())])
    }];
    if size > 0 {
        parts.push(crate::domain::format_bytes(size));
    }
    if !show_hidden && hidden > 0 {
        parts.push(if english {
            format!("· {hidden} hidden")
        } else {
            i18n_args("· {hidden} hidden", &[("hidden", &hidden.to_string())])
        });
    }
    parts.join("  ")
}

/// English catalog key for a column header.
#[must_use]
pub fn filer_column_label(column: crate::domain::FilerSortBy) -> &'static str {
    i18n(column.label())
}

/// Translate an English file-type catalog key returned by the domain model.
/// Unknown extensions come back as `"{EXT} file"`; those fall back to the
/// `"{extension} file"` catalog pattern so Chinese still renders `"{EXT} 文件"`.
#[must_use]
pub fn localized_filer_type(key: &str) -> String {
    let translated = i18n(key);
    if term_i18n::language() == Language::Chinese && translated == key {
        if let Some(extension) = key.strip_suffix(" file") {
            return i18n_args("{extension} file", &[("extension", extension)]);
        }
    }
    translated.to_string()
}

/// Row of the Files "more" and blank-area menus, shared with the app's native popups.
/// Callers attach the click handler.
pub fn filer_menu_row(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    shortcut: &'static str,
    enabled: bool,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    create_menu_row(id, gpui::transparent_black())
        .pr(px(10.0))
        .gap(px(8.0))
        .when(enabled, |el| {
            el.cursor_pointer().hover(|s| s.bg(to_hsla(ui.menu_hover)))
        })
        .when(!enabled, |el| el.opacity(0.45))
        .child(create_icon(icon, 14.0, to_hsla(ui.muted)))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(term_ui::ui_text_size(11.5))
                .text_color(to_hsla(ui.ink))
                .child(i18n(label)),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_size(term_ui::ui_text_size(11.0))
                .text_color(to_hsla(ui.muted))
                .child(shortcut),
        )
}

/// Row of the Files row context menu, shared with the app's native popups.
/// Callers attach the click handler.
pub fn filer_context_row(
    id: (&'static str, usize),
    icon: IconName,
    label: &'static str,
    hint: &'static str,
    enabled: bool,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    create_menu_row(id, gpui::transparent_black())
        .gap(px(8.0))
        .when(enabled, |el| {
            el.cursor_pointer()
                .hover(|style| style.bg(to_hsla(ui.menu_hover)))
        })
        .when(!enabled, |el| el.opacity(0.45))
        .child(create_icon(icon, 14.0, to_hsla(ui.muted)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(term_ui::ui_text_size(11.5))
                .text_color(to_hsla(ui.ink))
                .child(i18n(label)),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_size(term_ui::ui_text_size(11.0))
                .text_color(to_hsla(ui.muted))
                .child(hint),
        )
}

impl Panel {
    fn apply_vertical_wheel(handle: &gpui::ScrollHandle, ev: &ScrollEvent) {
        let dy = match ev.delta {
            ScrollDelta::Lines(pt) => pt.y * 28.0,
            ScrollDelta::Pixels(pt) => pt.y / px(1.0),
        };
        if dy.abs() <= 0.1 {
            return;
        }
        let cur = handle.offset();
        let max_y = (handle.max_offset().y / px(1.0)).max(0.0);
        let next_y = ((cur.y / px(1.0)) + dy).clamp(-max_y, 0.0);
        handle.set_offset(point(cur.x, px(next_y)));
    }

    fn update_scrollbar_drag(&mut self, x: f32, y: f32) {
        let Some(drag) = self.state.scrollbar_drag else {
            return;
        };
        let handle = match drag.axis {
            ScrollAxis::Vertical => self.scroll_v.clone(),
            ScrollAxis::Horizontal => self.scroll_h.clone(),
        };
        let horizontal = drag.axis == ScrollAxis::Horizontal;
        let current = handle.offset();
        let max_offset = if horizontal {
            handle.max_offset().x / px(1.0)
        } else {
            handle.max_offset().y / px(1.0)
        };
        let position = if horizontal { x } else { y };
        let next = (drag.start_offset
            - (position - drag.start_mouse) / drag.travel.max(1.0) * max_offset)
            .clamp(-max_offset, 0.0);
        if horizontal {
            handle.set_offset(point(px(next), current.y));
        } else {
            handle.set_offset(point(current.x, px(next)));
        }
    }

    fn render_v_scrollbar(&self, ui: &UiTokens, cx: &mut Context<Self>) -> AnyElement {
        let handle = self.scroll_v.clone();
        let handle_paint = handle.clone();
        let handle_click = handle.clone();
        let is_dragging = matches!(
            self.state.scrollbar_drag,
            Some(ScrollbarDrag {
                axis: ScrollAxis::Vertical,
                ..
            })
        );
        let is_hovered = self.state.scrollbar_hover == Some(ScrollAxis::Vertical);
        let thumb_col = if is_dragging {
            to_hsla(ui.sb_thumb_active)
        } else if is_hovered {
            to_hsla(ui.sb_thumb_hover)
        } else {
            to_hsla(ui.sb_thumb)
        };
        let has_overflow = handle.max_offset().y > px(1.0);
        let weak_self = cx.entity().downgrade();
        let track_bounds = std::rc::Rc::new(std::cell::Cell::new(None::<Bounds<Pixels>>));
        let track_prepaint = track_bounds.clone();
        div()
            .absolute()
            .top(px(25.0))
            .right_0()
            .bottom(px(10.0))
            .w(px(10.0))
            .child(
                canvas(
                    move |bounds, window, _cx| {
                        track_prepaint.set(Some(bounds));
                        let now_overflow = handle_paint.max_offset().y > px(1.0);
                        if now_overflow != has_overflow {
                            let w = weak_self.clone();
                            window.on_next_frame(move |_, app| {
                                let _ = w.update(app, |_, vcx| vcx.notify());
                            });
                        }
                        (
                            handle_paint.offset().y / px(1.0),
                            handle_paint.max_offset().y / px(1.0),
                        )
                    },
                    move |bounds: Bounds<Pixels>,
                          (off_y, max_y): (f32, f32),
                          window: &mut Window,
                          _cx| {
                        if max_y <= 1.0 {
                            return;
                        }
                        let geometry =
                            create_scrollbar_geometry(bounds.size.height / px(1.0), max_y, off_y);
                        window.paint_quad(fill(
                            Bounds::new(
                                point(
                                    bounds.origin.x + px(2.0),
                                    bounds.origin.y + px(geometry.thumb_start),
                                ),
                                size(px(6.0), px(geometry.thumb_size)),
                            ),
                            thumb_col,
                        ));
                    },
                )
                .size_full(),
            )
            .when(has_overflow, |el| {
                let handle_wheel = handle.clone();
                el.child(
                    div()
                        .id("metro-sb-filer-v")
                        .occlude()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .cursor_default()
                        .on_scroll(cx.listener(move |_, ev: &ScrollEvent, _, cx| {
                            cx.stop_propagation();
                            Self::apply_vertical_wheel(&handle_wheel, ev);
                            cx.notify();
                        }))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            let next = if *hovered {
                                Some(ScrollAxis::Vertical)
                            } else {
                                None
                            };
                            if this.state.scrollbar_hover != next {
                                this.state.scrollbar_hover = next;
                                cx.notify();
                            }
                        }))
                        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                            if matches!(
                                this.state.scrollbar_drag,
                                Some(ScrollbarDrag {
                                    axis: ScrollAxis::Vertical,
                                    ..
                                })
                            ) {
                                this.update_scrollbar_drag(
                                    ev.position.x / px(1.0),
                                    ev.position.y / px(1.0),
                                );
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(move |this, _: &MouseUpEvent, _, cx| {
                                if matches!(
                                    this.state.scrollbar_drag,
                                    Some(ScrollbarDrag {
                                        axis: ScrollAxis::Vertical,
                                        ..
                                    })
                                ) {
                                    this.state.scrollbar_drag = None;
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let max_y = (handle_click.max_offset().y / px(1.0)).max(1.0);
                                let Some(b) = track_bounds.get() else {
                                    return;
                                };
                                let cur_off = handle_click.offset().y / px(1.0);
                                let geometry = create_scrollbar_geometry(
                                    b.size.height / px(1.0),
                                    max_y,
                                    cur_off,
                                );
                                let thumb_h = geometry.thumb_size;
                                let track_h = geometry.track_size;
                                let thumb_top = geometry.thumb_start;
                                let rel_y = (ev.position.y / px(1.0)) - (b.origin.y / px(1.0));
                                let start_off =
                                    if rel_y >= thumb_top && rel_y <= thumb_top + thumb_h {
                                        cur_off
                                    } else {
                                        let click_frac = ((rel_y - thumb_h * 0.5 - geometry.inset)
                                            / (track_h - thumb_h).max(1.0))
                                        .clamp(0.0, 1.0);
                                        let next_off = -(click_frac * max_y);
                                        let cur_pt = handle_click.offset();
                                        handle_click.set_offset(point(cur_pt.x, px(next_off)));
                                        next_off
                                    };
                                this.state.scrollbar_drag = Some(ScrollbarDrag {
                                    axis: ScrollAxis::Vertical,
                                    start_mouse: ev.position.y / px(1.0),
                                    start_offset: start_off,
                                    travel: (track_h - thumb_h).max(1.0),
                                });
                                cx.notify();
                            }),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_h_scrollbar(&self, ui: &UiTokens, cx: &mut Context<Self>) -> AnyElement {
        let handle = self.scroll_h.clone();
        let handle_paint = handle.clone();
        let handle_click = handle.clone();
        let is_dragging = matches!(
            self.state.scrollbar_drag,
            Some(ScrollbarDrag {
                axis: ScrollAxis::Horizontal,
                ..
            })
        );
        let is_hovered = self.state.scrollbar_hover == Some(ScrollAxis::Horizontal);
        let thumb_col = if is_dragging {
            to_hsla(ui.sb_thumb_active)
        } else if is_hovered {
            to_hsla(ui.sb_thumb_hover)
        } else {
            to_hsla(ui.sb_thumb)
        };
        let has_overflow = handle.max_offset().x > px(1.0);
        let weak_self = cx.entity().downgrade();
        let track_bounds = std::rc::Rc::new(std::cell::Cell::new(None::<Bounds<Pixels>>));
        let track_prepaint = track_bounds.clone();
        div()
            .absolute()
            .left(px(0.0))
            .right(px(10.0))
            .bottom_0()
            .h(px(10.0))
            .child(
                canvas(
                    move |bounds, window, _cx| {
                        track_prepaint.set(Some(bounds));
                        let now_overflow = handle_paint.max_offset().x > px(1.0);
                        if now_overflow != has_overflow {
                            let w = weak_self.clone();
                            window.on_next_frame(move |_, app| {
                                let _ = w.update(app, |_, vcx| vcx.notify());
                            });
                        }
                        (
                            handle_paint.offset().x / px(1.0),
                            handle_paint.max_offset().x / px(1.0),
                        )
                    },
                    move |bounds: Bounds<Pixels>,
                          (off_x, max_x): (f32, f32),
                          window: &mut Window,
                          _cx| {
                        if max_x <= 1.0 {
                            return;
                        }
                        let geometry =
                            create_scrollbar_geometry(bounds.size.width / px(1.0), max_x, off_x);
                        window.paint_quad(fill(
                            Bounds::new(
                                point(
                                    bounds.origin.x + px(geometry.thumb_start),
                                    bounds.origin.y + px(2.0),
                                ),
                                size(px(geometry.thumb_size), px(6.0)),
                            ),
                            thumb_col,
                        ));
                    },
                )
                .size_full(),
            )
            .when(has_overflow, |el| {
                let h_handle_wheel = handle.clone();
                let v_handle_wheel = self.scroll_v.clone();
                el.child(
                    div()
                        .id("metro-sb-filer-h")
                        .occlude()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .cursor_default()
                        .on_scroll(cx.listener(move |_, ev: &ScrollEvent, _, cx| {
                            cx.stop_propagation();
                            if ev.modifiers.shift {
                                let dx = match ev.delta {
                                    ScrollDelta::Lines(pt) => pt.y * 28.0,
                                    ScrollDelta::Pixels(pt) => pt.y / px(1.0),
                                };
                                if dx.abs() > 0.1 {
                                    let cur = h_handle_wheel.offset();
                                    let max_x = (h_handle_wheel.max_offset().x / px(1.0)).max(0.0);
                                    let next_x = ((cur.x / px(1.0)) + dx).clamp(-max_x, 0.0);
                                    h_handle_wheel.set_offset(point(px(next_x), cur.y));
                                }
                            } else {
                                Self::apply_vertical_wheel(&v_handle_wheel, ev);
                            }
                            cx.notify();
                        }))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            let next = if *hovered {
                                Some(ScrollAxis::Horizontal)
                            } else {
                                None
                            };
                            if this.state.scrollbar_hover != next {
                                this.state.scrollbar_hover = next;
                                cx.notify();
                            }
                        }))
                        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                            if matches!(
                                this.state.scrollbar_drag,
                                Some(ScrollbarDrag {
                                    axis: ScrollAxis::Horizontal,
                                    ..
                                })
                            ) {
                                this.update_scrollbar_drag(
                                    ev.position.x / px(1.0),
                                    ev.position.y / px(1.0),
                                );
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(move |this, _: &MouseUpEvent, _, cx| {
                                if matches!(
                                    this.state.scrollbar_drag,
                                    Some(ScrollbarDrag {
                                        axis: ScrollAxis::Horizontal,
                                        ..
                                    })
                                ) {
                                    this.state.scrollbar_drag = None;
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let max_x = (handle_click.max_offset().x / px(1.0)).max(1.0);
                                let Some(b) = track_bounds.get() else {
                                    return;
                                };
                                let cur_off = handle_click.offset().x / px(1.0);
                                let geometry = create_scrollbar_geometry(
                                    b.size.width / px(1.0),
                                    max_x,
                                    cur_off,
                                );
                                let thumb_w = geometry.thumb_size;
                                let track_w = geometry.track_size;
                                let thumb_left = geometry.thumb_start;
                                let rel_x = (ev.position.x / px(1.0)) - (b.origin.x / px(1.0));
                                let start_off =
                                    if rel_x >= thumb_left && rel_x <= thumb_left + thumb_w {
                                        cur_off
                                    } else {
                                        let click_frac = ((rel_x - thumb_w * 0.5 - geometry.inset)
                                            / (track_w - thumb_w).max(1.0))
                                        .clamp(0.0, 1.0);
                                        let next_off = -(click_frac * max_x);
                                        let cur_pt = handle_click.offset();
                                        handle_click.set_offset(point(px(next_off), cur_pt.y));
                                        next_off
                                    };
                                this.state.scrollbar_drag = Some(ScrollbarDrag {
                                    axis: ScrollAxis::Horizontal,
                                    start_mouse: ev.position.x / px(1.0),
                                    start_offset: start_off,
                                    travel: (track_w - thumb_w).max(1.0),
                                });
                                cx.notify();
                            }),
                        ),
                )
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_editable_field(
        &self,
        id: SharedString,
        field: FilesField,
        text: String,
        display: String,
        panel_focus: PanelFocus,
        colors: EditableTextColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let field_focused = self.active_field == field && panel_focus.focused;
        let (anchor, cursor) = self.edit_selection(&text);
        let selection = (anchor != cursor).then(|| (anchor.min(cursor), anchor.max(cursor)));
        let content = render_editable_text(
            &text,
            &display,
            field_focused && panel_focus.window_active,
            cursor,
            Self::visible_selection(field_focused, panel_focus.window_active, selection),
            self.caret_paintable(
                field,
                panel_focus.focused,
                panel_focus.window_active,
                selection,
            ),
            colors,
        );
        let viewport = self
            .text_viewports
            .borrow_mut()
            .entry(field)
            .or_default()
            .clone();
        let focus = self.focus_handle.clone();
        let entity = cx.entity();
        let down_entity = entity.clone();
        let drag_entity = entity.clone();
        let up_entity = entity;
        create_scrolling_text_hitbox(
            id,
            text,
            content,
            false,
            viewport,
            field_focused.then_some(cursor),
            move |pos, ev, window, app| {
                window.focus(&focus, app);
                down_entity.update(app, |panel, cx| {
                    panel.active_field = field;
                    let len = panel.field_text().map_or(0, str::len);
                    let cursor = pos.min(len);
                    panel.edit_cursor = cursor;
                    if !ev.modifiers.shift {
                        panel.edit_anchor = cursor;
                    }
                    if ev.click_count >= 2 {
                        panel.edit_anchor = 0;
                        panel.edit_cursor = len;
                    }
                    panel.edit_dragging = ev.click_count < 2;
                    panel.ime_marked = None;
                    panel.reset_caret();
                    cx.notify();
                });
            },
            move |pos, app| {
                drag_entity.update(app, |panel, cx| {
                    if panel.edit_dragging && panel.active_field == field {
                        let len = panel.field_text().map_or(0, str::len);
                        panel.edit_cursor = pos.min(len);
                        panel.reset_caret();
                        cx.notify();
                    }
                });
            },
            move |app| {
                up_entity.update(app, |panel, _| panel.edit_dragging = false);
            },
        )
        .into_any_element()
    }

    fn render_filer_panel(
        &self,
        theme: &term_theme::MetroTheme,
        panel_focus: PanelFocus,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = &theme.ui;
        let m = &theme.metrics;
        let accent = theme
            .ui
            .session_tab_top_accent
            .unwrap_or(theme.ui.primary_button_bg);
        let rows = self.filer_rows(&*cx);
        let selected = self.filer_selected_keys(&*cx);
        let path_text = self.filer_path_text(&*cx);
        let is_path_focused = self.active_field == FilesField::Path && panel_focus.focused;
        let is_search_focused = self.active_field == FilesField::Search && panel_focus.focused;
        let (sort_by, sort_asc) = self.filer_sort(&*cx);
        let col_widths = self.state.filer.column_widths;
        let table_min_w = self.state.filer.total_columns_width();
        let filer_more_probe = self.state.more_bounds.clone();
        let h_scroll_for_wheel = self.scroll_h.clone();
        let v_scroll_for_head = self.scroll_v.clone();
        let show_hidden = self.state.filer.show_hidden;
        let mut footer_summary = filer_footer_summary(&rows, &selected, show_hidden);
        if let Some(note) = self.filer_status_note(&*cx) {
            footer_summary.push_str("  ·  ");
            footer_summary.push_str(&note);
        }
        let search_open = self.state.filer.search_open;
        let search_query = self.state.filer.search_query.clone();
        let follow_terminal = self.state.filer.follow_terminal;
        let more_open = self.host.popup_open(FilesPopup::More, &*cx);
        let follow_terminal_label = if follow_terminal {
            "Follow terminal folder: on"
        } else {
            "Follow terminal folder: off"
        };
        div()
            .id("filer-focus-region")
            .key_context("Filer")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|panel, ev: &KeyDownEvent, window, cx| {
                panel.on_key_down(ev, window, cx);
            }))
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus_handle, cx);
            }))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if let Some(drag) = this.state.column_drag {
                    let delta_x = (ev.position.x / px(1.0)) - drag.start_x;
                    this.resize_column(drag.col_idx, drag.start_width + delta_x);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.state.column_drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .when(
                self.filer_is_remote(&*cx),
                |el| {
                    el.on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                        this.apply_filer_action(
                            FilerAction::DropPaths(paths.paths().to_vec()),
                            cx,
                        );
                    }))
                },
            )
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
                                el.child(create_ime_anchor(cx.entity(), self.focus_handle.clone()))
                            })
                            .mr(px(2.0))
                            .flex_1()
                            .h(px(26.0))
                            .px(px(term_ui::METRO_INPUT_INSET))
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
                                window.focus(&this.focus_handle, cx);
                                if this.active_field != FilesField::Path {
                                    this.active_field = FilesField::Path;
                                    this.edit_anchor = this.state.path_draft.len();
                                    this.edit_cursor = this.edit_anchor;
                                    this.ime_marked = None;
                                }
                                this.reset_caret();
                                cx.notify();
                            }))
                            .child(self.render_editable_field(
                                SharedString::from("filer-path-hitbox"),
                                FilesField::Path,
                                path_text.clone(),
                                path_text,
                                panel_focus,
                                EditableTextColors {
                                    text: to_hsla(ui.ink),
                                    caret: to_hsla(ui.caret),
                                    selection: to_hsla(ui.control_focus),
                                    placeholder: to_hsla(ui.placeholder),
                                },
                                cx,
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
                            i18n("Go to parent folder"),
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
                            i18n("Back to previous folder"),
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
                            i18n("Refresh folder"),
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
                                .bg(if more_open {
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
                                    if this.host.popup_open(FilesPopup::More, &*cx) {
                                        this.host.close_popovers(&mut *cx);
                                    } else {
                                        this.host.open_popup(FilesPopup::More, window, &mut *cx);
                                    }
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
                                    if more_open || show_hidden {
                                        to_hsla(accent)
                                    } else {
                                        to_hsla(ui.muted)
                                    },
                                )),
                            i18n("More file options"),
                            ui,
                        ),
                    ),
            )
            .when(search_open, |el| {
                let search_text = if search_query.is_empty() && !is_search_focused {
                    i18n("Search in this folder…").to_string()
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
                                    el.child(create_ime_anchor(
                                        cx.entity(),
                                        self.focus_handle.clone(),
                                    ))
                                })
                                .flex_1()
                                .h(px(26.0))
                                .px(px(term_ui::METRO_INPUT_INSET))
                                .bg(to_hsla(ui.filter_bg))
                                .border_1()
                                .border_color(if is_search_focused {
                                    to_hsla(ui.control_focus)
                                } else {
                                    to_hsla(ui.filter_line)
                                })
                                .when(theme.mode == term_theme::MetroThemeMode::Dark, |el| {
                                    el.hover(|s| {
                                        s.border_color(to_hsla(ui.control_focus))
                                            .bg(to_hsla(ui.control_hover))
                                    })
                                })
                                .flex()
                                .items_center()
                                .gap(px(term_ui::METRO_INPUT_ICON_GAP))
                                .cursor_text()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.apply_filer_action_with_window(
                                        FilerAction::FocusSearch,
                                        window,
                                        cx,
                                    );
                                }))
                                .child(create_icon(IconName::Search, 14.0, to_hsla(ui.muted)))
                                .child(self.render_editable_field(
                                    SharedString::from("filer-search-hitbox"),
                                    FilesField::Search,
                                    search_query.clone(),
                                    search_text,
                                    panel_focus,
                                    EditableTextColors {
                                        text: to_hsla(ui.ink),
                                        caret: to_hsla(ui.caret),
                                        selection: to_hsla(ui.control_focus),
                                        placeholder: to_hsla(ui.placeholder),
                                    },
                                    cx,
                                )),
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
                                i18n("Close folder search"),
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
                            .track_scroll(&self.scroll_h)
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
                                            .gap(px(crate::domain::FILER_COLUMN_GAP_PX))
                                            .on_scroll(cx.listener(
                                                move |_, ev: &ScrollEvent, _, cx| {
                                                    if !ev.modifiers.shift {
                                                        cx.stop_propagation();
                                                        Self::apply_vertical_wheel(
                                                            &v_scroll_for_head,
                                                            ev,
                                                        );
                                                        cx.notify();
                                                    }
                                                },
                                            ))
                                            .children(crate::domain::FilerSortBy::ALL.into_iter().map(|col| {
                                                let col_idx = col.col_index();
                                                let col_w = col_widths[col_idx];
                                                let is_sorted = sort_by == col;
                                                let right_align = col.is_right_aligned();
                                                let is_resizer_active = self.state.hovered_resizer
                                                    == Some(col_idx)
                                                    || matches!(
                                                        self.state.column_drag,
                                                        Some(ColumnResizeDrag { col_idx: c, .. })
                                                            if c == col_idx
                                                    );
                                                div()
                                                    .relative()
                                                    .w(px(col_w))
                                                    .h_full()
                                                    .flex_shrink_0()
                                                    .child({
                                                        let column = {
                                                            let c = MetroTableColumn::fixed(
                                                                i18n(col.label()),
                                                                col_w,
                                                            )
                                                            .sortable();
                                                            let c = if right_align {
                                                                c.right_aligned()
                                                            } else {
                                                                c
                                                            };
                                                            let c = if is_sorted {
                                                                c.sorted(sort_asc)
                                                            } else {
                                                                c
                                                            };
                                                            c.tooltip(i18n_args(
                                                                "Sort by {column}",
                                                                &[(
                                                                    "column",
                                                                    filer_column_label(col),
                                                                )],
                                                            ))
                                                        };
                                                        create_table_header_cell(
                                                            ("filer-th", col_idx),
                                                            &column,
                                                            ui,
                                                            px(m.ui_font_size),
                                                            false,
                                                            4.0,
                                                        )
                                                        .size_full()
                                                        .pr(px(2.0))
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.apply_filer_action(
                                                                FilerAction::Sort(col),
                                                                cx,
                                                            );
                                                            cx.notify();
                                                        }))
                                                    })
                                                    .child(
                                                        create_table_resizer(
                                                            ("filer-col-resizer", col_idx),
                                                            col_w,
                                                            is_resizer_active,
                                                            ui,
                                                        )
                                                        .on_hover(cx.listener(
                                                            move |this, hovered: &bool, _, cx| {
                                                                let next = if *hovered {
                                                                    Some(col_idx)
                                                                } else {
                                                                    None
                                                                };
                                                                if this.state.hovered_resizer != next {
                                                                    this.state.hovered_resizer = next;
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
                                                                            FilerAction::ResetColumn(
                                                                                col_idx,
                                                                            ),
                                                                            cx,
                                                                        );
                                                                        this.state.column_drag = None;
                                                                    } else {
                                                                        this.state.column_drag =
                                                                            Some(ColumnResizeDrag {
                                                                                col_idx,
                                                                                start_x: ev
                                                                                    .position
                                                                                    .x
                                                                                    / px(1.0),
                                                                                start_width: col_w,
                                                                            });
                                                                    }
                                                                    cx.notify();
                                                                },
                                                            ),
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
                                            .on_mouse_down(
                                                MouseButton::Right,
                                                cx.listener(
                                                    move |this, ev: &MouseDownEvent, window, cx| {
                                                        cx.stop_propagation();
                                                        this.host.dismiss_tooltips(&mut *cx);
                                                        this.host.close_popovers(&mut *cx);
                                                        let x = ev.position.x / px(1.0);
                                                        let y = ev.position.y / px(1.0);
                                                        this.state.more_bounds.set(Some(
                                                            Bounds::new(
                                                                point(px(x), px(y)),
                                                                size(px(1.0), px(1.0)),
                                                            ),
                                                        ));
                                                        this.state.blank_context_pos = (x, y);
                                                        this.host.open_popup(
                                                            FilesPopup::BlankContext,
                                                            window,
                                                            &mut *cx,
                                                        );
                                                        this.active_field = FilesField::None;
                                                        window.focus(&this.focus_handle, cx);
                                                        cx.notify();
                                                    },
                                                ),
                                            )
                                            .overflow_y_scroll()
                                            .restrict_scroll_to_axis()
                                            .track_scroll(&self.scroll_v)
                                            .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| {
                                                cx.notify();
                                            }))
                                            .flex()
                                            .flex_col()
                                            .children(rows.into_iter().enumerate().map(|(idx, row)| {
                                                self.render_filer_row(
                                                    idx,
                                                    row,
                                                    &selected,
                                                    &col_widths,
                                                    ui,
                                                    m,
                                                    cx,
                                                )
                                            })),
                                    ),
                            ),
                    )
                    .child(self.render_v_scrollbar(ui, cx))
                    .child(self.render_h_scrollbar(ui, cx)),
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
                                    i18n("Send selected path to terminal"),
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
                                    i18n("Go to terminal folder"),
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
                                    i18n(follow_terminal_label),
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
    #[allow(clippy::too_many_arguments)]
    fn render_filer_row(
        &self,
        idx: usize,
        row: FilerRow,
        selected: &HashSet<String>,
        col_widths: &[f32; 7],
        ui: &UiTokens,
        m: &term_theme::MetroMetrics,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
            (i18n("Name").into(), row.name.clone()),
            (i18n("Modified").into(), modified.clone()),
            (i18n("Type").into(), kind.clone()),
            (
                i18n("Size").into(),
                if row.is_dir {
                    "—".into()
                } else {
                    size.clone()
                },
            ),
            (i18n("Permissions").into(), permissions.clone()),
            (i18n("Owner").into(), row.owner.clone()),
            (i18n("Group").into(), row.group.clone()),
        ];
        let cell = |w: f32, txt: String, right: bool, col_hsla: Hsla| {
            let column = {
                let c = MetroTableColumn::fixed("", w);
                if right { c.right_aligned() } else { c }
            };
            create_table_cell(&column, px(m.ui_font_size))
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
                .gap(px(crate::domain::FILER_COLUMN_GAP_PX))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        window.focus(&this.focus_handle, cx);
                        this.active_field = FilesField::None;
                        if ev.click_count >= 2 {
                            // Double click only opens; the second click must not
                            // toggle the selection made by the first.
                            if row_for_left.is_dir {
                                this.apply_filer_action(
                                    FilerAction::Open {
                                        key: row_for_left.key.clone(),
                                        name: row_for_left.name.clone(),
                                        is_dir: row_for_left.is_dir,
                                    },
                                    cx,
                                );
                            }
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

    /// Render the in-window "More file options" / blank context popover.
    #[allow(clippy::too_many_arguments)]
    pub fn render_more_popover_menu(
        &self,
        ui: &UiTokens,
        rows: Vec<FilerMenuRow>,
        left_x: f32,
        top_y: f32,
        menu_w: f32,
        menu_h: f32,
        win_h: f32,
        opens_down: bool,
        anim_seq: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slide_dir = if opens_down { -5.0_f32 } else { 5.0_f32 };
        create_menu_panel("popover-filer-more", ui)
            .occlude()
            .absolute()
            .top(px(top_y))
            .left(px(left_x))
            .w(px(menu_w))
            .h(px(menu_h.min((win_h - 12.0).max(50.0))))
            .shadow(create_floating_menu_shadows(ui))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                create_menu_scroll_content("popover-filer-more-scroll").children(
                    rows.into_iter().map(
                        |FilerMenuRow {
                             action,
                             id,
                             icon,
                             label,
                             hint,
                             enabled,
                             separator_before,
                         }| {
                            div()
                                .flex()
                                .flex_col()
                                .when(separator_before, |el| el.child(create_menu_separator(ui)))
                                .child(filer_menu_row(id, icon, label, hint, enabled, ui).when(
                                    enabled,
                                    |el| {
                                        el.on_click(cx.listener(move |panel, _, window, cx| {
                                            panel.handle_filer_more_action(action, window, cx);
                                        }))
                                    },
                                ))
                        },
                    ),
                ),
            )
            .with_animation(
                ("pop-fl-anim", anim_seq),
                gpui::Animation::new(std::time::Duration::from_millis(135))
                    .with_easing(|t| 1.0 - (1.0 - t).powi(4)),
                move |el, delta| {
                    el.opacity(0.18 + 0.82 * delta)
                        .top(px(top_y + slide_dir * (1.0 - delta)))
                },
            )
            .into_any_element()
    }

    /// Render the in-window row context menu at window-relative coordinates.
    #[allow(clippy::too_many_arguments)]
    pub fn render_row_context_menu(
        &self,
        ui: &UiTokens,
        rows: Vec<FilerMenuRow>,
        x: f32,
        y: f32,
        menu_w: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        create_positioned_menu_panel("popover-filer-row", ui, x, y, menu_w)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .children(rows.into_iter().map(
                |FilerMenuRow {
                     action,
                     icon,
                     label,
                     hint,
                     enabled,
                     separator_before,
                     ..
                 }| {
                    let row = filer_context_row(
                        ("popover-filer-context-item", action),
                        icon,
                        label,
                        hint,
                        enabled,
                        ui,
                    )
                    .when(enabled, |el| {
                        el.on_click(cx.listener(move |panel, _, window, cx| {
                            panel.handle_filer_row_context_action(action, window, cx)
                        }))
                    });
                    div()
                        .flex()
                        .flex_col()
                        .when(separator_before, |el| el.child(create_menu_separator(ui)))
                        .child(row)
                },
            ))
            .into_any_element()
    }

    /// Render the full-window inline file operation dialog overlay.
    #[allow(clippy::too_many_arguments)]
    pub fn render_operation_overlay(
        &self,
        theme: &term_theme::MetroTheme,
        status_message: &str,
        panel_focus: PanelFocus,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = &theme.ui;
        let op = self.state.operation.unwrap_or(FilerOperation::CreateFolder);
        let title = match op {
            FilerOperation::CreateFolder => "New folder",
            FilerOperation::Rename => "Rename",
            FilerOperation::Delete => "Confirm deletion",
            FilerOperation::Move => "Move to folder",
            FilerOperation::Copy => "Copy to folder",
            FilerOperation::Permissions => "Change permissions...",
        };
        let hint = match op {
            FilerOperation::Delete if self.remote_batch_pending() => {
                i18n_args(
                    "Permanently delete {count} remote items and all directory contents? Concurrent replacement may affect other files. This cannot be undone.",
                    &[("count", &self.remote_batch_count().to_string())],
                )
            }
            FilerOperation::Copy if self.remote_batch_pending() => i18n("Destination folder; copies directories, regular files and symbolic links without following links.").to_string(),
            FilerOperation::Permissions if self.remote_batch_pending() => i18n("Mode 000–777; files and directories only. Concurrent replacement may affect a different target.").to_string(),
            FilerOperation::Delete if self.state.operation_paths.len() > 1 => {
                i18n_args(
                    "Permanently delete {count} selected items? This cannot be undone.",
                    &[("count", &self.state.operation_paths.len().to_string())],
                )
            }
            FilerOperation::Delete => {
                let path = self
                    .state
                    .filer
                    .selected_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                i18n_args(
                    "Permanently delete {path}? This cannot be undone.",
                    &[("path", &path)],
                )
            }
            FilerOperation::Move | FilerOperation::Copy => {
                i18n("Enter an absolute or relative destination path:").to_string()
            }
            FilerOperation::Permissions if cfg!(windows) => i18n("Windows: enter mode 000–777. This replaces the ACL and disables inheritance; accounts may lose access. Mapping is approximate; unsupported modes are rejected.").to_string(),
            FilerOperation::Permissions => {
                i18n("Enter an octal mode from 000 to 777.").to_string()
            }
            _ => i18n("Enter a name:").to_string(),
        };
        let focused = self.active_field == FilesField::Operation && panel_focus.focused;
        let text = self.state.operation_text.clone();
        let status_message = status_message.to_string();
        let theme_is_dark = theme.mode == term_theme::MetroThemeMode::Dark;
        div()
            .id("filer-operation-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(gpui::black().opacity(0.45))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.active_field = FilesField::None;
                    this.ime_marked = None;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(390.0))
                    .max_w_full()
                    .bg(to_hsla(ui.menu_bg))
                    .border_1()
                    .border_color(to_hsla(ui.window_border))
                    .shadow(create_floating_menu_shadows(ui))
                    .flex()
                    .flex_col()
                    .child(create_dialog_embedded_titlebar(
                        ui,
                        i18n("Files"),
                        i18n(title),
                        div(),
                    ))
                    .child(
                        create_dialog_padded_content()
                            .child(
                                div()
                                    .text_size(term_ui::ui_text_size(12.0))
                                    .text_color(to_hsla(ui.ink))
                                    .child(hint),
                            )
                            .when(op != FilerOperation::Delete, |el| {
                                el.child(
                                    div()
                                        .id("filer-operation-input")
                                        .relative()
                                        .when(focused, |el| {
                                            el.child(create_ime_anchor(
                                                cx.entity(),
                                                self.focus_handle.clone(),
                                            ))
                                        })
                                        .h(px(26.0))
                                        .px(px(8.0))
                                        .bg(to_hsla(ui.control_bg))
                                        .border_1()
                                        .border_color(to_hsla(if !theme_is_dark || focused {
                                            ui.control_focus
                                        } else {
                                            ui.control_line
                                        }))
                                        .when(theme_is_dark, |el| {
                                            el.hover(|s| {
                                                s.border_color(to_hsla(ui.control_focus))
                                                    .bg(to_hsla(ui.control_hover))
                                            })
                                        })
                                        .overflow_hidden()
                                        .flex()
                                        .items_center()
                                        .text_size(term_ui::ui_text_size(12.0))
                                        .text_color(to_hsla(ui.ink))
                                        .cursor_text()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            window.focus(&this.focus_handle, cx);
                                            if this.active_field != FilesField::Operation {
                                                this.active_field = FilesField::Operation;
                                                this.edit_anchor = this.state.operation_text.len();
                                                this.edit_cursor = this.edit_anchor;
                                                this.ime_marked = None;
                                            }
                                            this.reset_caret();
                                            cx.notify();
                                        }))
                                        .child(self.render_editable_field(
                                            SharedString::from("filer-operation-hitbox"),
                                            FilesField::Operation,
                                            text.clone(),
                                            text,
                                            panel_focus,
                                            EditableTextColors {
                                                text: to_hsla(ui.ink),
                                                caret: to_hsla(ui.caret),
                                                selection: to_hsla(ui.control_focus),
                                                placeholder: to_hsla(ui.placeholder),
                                            },
                                            cx,
                                        )),
                                )
                            })
                            .when(
                                status_message.starts_with(i18n("File operation failed")),
                                |el| {
                                    el.child(
                                        div()
                                            .text_size(term_ui::ui_text_size(12.0))
                                            .text_color(to_hsla(ui.ink))
                                            .child(status_message),
                                    )
                                },
                            ),
                    )
                    .child(
                        create_dialog_footer(ui)
                            .child(
                                create_dialog_secondary_button("filer-operation-cancel", ui)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.state.operation = None;
                                        this.state.remote.pending = None;
                                        this.active_field = FilesField::None;
                                        this.ime_marked = None;
                                        cx.notify();
                                    }))
                                    .child(i18n("Cancel")),
                            )
                            .child(
                                (if matches!(op, FilerOperation::Delete) {
                                    create_dialog_danger_button("filer-operation-confirm", ui)
                                } else {
                                    create_dialog_primary_button("filer-operation-confirm", ui)
                                })
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.submit_filer_operation(cx)),
                                )
                                .child(i18n(
                                    if matches!(op, FilerOperation::Delete) {
                                        "Delete"
                                    } else {
                                        "OK"
                                    },
                                )),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.host.theme(&*cx);
        let remote = self.filer_is_remote(&*cx);
        if !remote && !self.local_filer_allowed(&*cx) {
            let ui = theme.ui;
            let identity = self.host.active_terminal_identity(&*cx).map_or_else(
                || i18n("No active terminal").to_string(),
                |(badge, host)| format!("{badge} · {host}"),
            );
            return div()
                .id("filer-unavailable")
                .flex_1()
                .w_full()
                .min_h_0()
                .overflow_hidden()
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .text_size(term_ui::ui_text_size(12.0))
                .text_color(to_hsla(ui.ink))
                .child(div().text_color(to_hsla(ui.muted)).child(identity))
                .child(div().child(i18n("Remote file access is unavailable")))
                .child(
                    div()
                        .text_color(to_hsla(ui.muted))
                        .child(i18n("No local paths or file operations are available for this session. Switch to a local terminal to use local files.")),
                )
                .into_any_element();
        }
        let focus = PanelFocus::new(&self.focus_handle, window);
        self.render_filer_panel(&theme, focus, cx)
            .into_any_element()
    }
}
