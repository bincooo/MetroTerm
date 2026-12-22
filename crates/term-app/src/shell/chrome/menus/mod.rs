//! 顶部菜单栏、下拉菜单与子菜单：状态操作、行构建、渲染与交互。

mod render;
mod rows;

use super::*;

impl Workbench {
    pub(in crate::shell) fn bump_menu_anim(&mut self) {
        self.menu_state.menu_anim_seq = self.menu_state.menu_anim_seq.wrapping_add(1);
    }

    pub(in crate::shell) fn set_open_menu(&mut self, next: Option<TopMenu>) {
        self.native_workbench_popup_open = false;
        if self.menu_state.open_menu != next {
            self.menu_state.open_menu = next;
            self.menu_state.open_submenu = None;
            self.menu_state.hovered_menu_code = None;
            self.bump_menu_anim();
        }
    }

    pub(in crate::shell) fn toggle_popover(&mut self, pop: FloatingPopover) {
        self.native_workbench_popup_open = false;
        self.menu_state.open_menu = None;
        self.menu_state.open_submenu = None;
        self.menu_state.hovered_menu_code = None;
        if self.active_popover == Some(pop) {
            self.active_popover = None;
        } else {
            self.active_popover = Some(pop);
            self.bump_menu_anim();
        }
    }

    pub(in crate::shell) fn show_native_top_menu(
        &mut self,
        menu: TopMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = TopMenu::ALL.iter().position(|item| *item == menu) else {
            return;
        };
        let Some(anchor) = self.menu_state.top_menu_bounds[index].get() else {
            return;
        };
        let Some(parent_window) = window.window_handle().downcast::<Workbench>() else {
            return;
        };
        let rows = self.build_top_menu_rows(menu, &*cx);
        let width = px(self.menu_popup_width(&rows, window, 100_000.0));
        let height = px(top_menu_height_at_scale(&rows, window.scale_factor()).min(
            (window.viewport_size().height / px(1.0) - (anchor.bottom() / px(1.0)) - 32.0)
                .max(120.0),
        ));
        let inset = px(term_ui::METRO_COMPACT_SHADOW_INSET);
        let origin = native_popup_origin(
            window.bounds().origin,
            anchor,
            term_ui::METRO_COMPACT_SHADOW_INSET,
            false,
        );
        let surface_bounds = clamp_popup_to_work_area(
            window,
            cx,
            shadowed_popup_bounds_scaled(origin, size(width, height), window.scale_factor()),
        );
        let parent = window.window_handle();
        let generation = self.menu_state.menu_anim_seq;
        let wb = cx.entity();
        cx.defer(move |app| {
            if wb.read(app).menu_state.open_menu != Some(menu)
                || wb.read(app).menu_state.menu_anim_seq != generation
            {
                return;
            }
            use gpui::popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions};
            let options = |kind| {
                workbench_popup_options(
                    surface_bounds,
                    kind,
                    WindowBackgroundAppearance::Transparent,
                )
            };
            let anchored = WindowKind::AnchoredPopup(PopupOptions {
                parent,
                anchor_rect: anchor,
                anchor: PopupAnchor::BottomLeft,
                gravity: PopupGravity::BottomRight,
                constraint_adjustment: PopupConstraintAdjustment::empty(),
                offset: point(-inset, px(0.0)),
                grab: false,
            });
            let open = |app: &mut App, opts| {
                let parent = wb.clone();
                app.open_window(opts, move |_, pcx| {
                    pcx.new(|cx| {
                        cx.observe(&parent, |_, _, cx| cx.notify()).detach();
                        NativeTopMenuWindow {
                            workbench: parent.downgrade(),
                            parent_window,
                            menu,
                            generation,
                            submenu: None,
                        }
                    })
                })
            };
            if open(app, options(anchored)).is_ok() || open(app, options(WindowKind::PopUp)).is_ok()
            {
                wb.update(app, |wb, cx| {
                    wb.native_workbench_popup_open = true;
                    cx.notify();
                });
            }
        });
    }

    pub(in crate::shell) fn show_native_submenu(
        &mut self,
        sub: SubMenuId,
        anchor: Bounds<Pixels>,
        window: &mut Window,
        parent_window: WindowHandle<Workbench>,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.menu_state.open_menu else {
            return;
        };
        let rows = self.build_submenu_rows(sub, &*cx);
        let width = px(self.menu_popup_width(&rows, window, 100_000.0));
        let height = px(top_menu_height_at_scale(&rows, window.scale_factor()));
        let inset = px(term_ui::METRO_COMPACT_SHADOW_INSET);
        let surface_bounds = clamp_popup_to_work_area(
            window,
            cx,
            submenu_shadowed_popup_bounds_scaled(
                window.bounds().origin,
                anchor,
                size(width, height),
                window.scale_factor(),
            ),
        );
        let popup_parent = window.window_handle();
        let generation = self.menu_state.menu_anim_seq;
        let sub_generation = self.menu_state.native_submenu_generation;
        let wb = cx.entity();
        cx.defer(move |app| {
            if wb.read(app).menu_state.open_menu != Some(menu)
                || wb.read(app).menu_state.menu_anim_seq != generation
                || wb.read(app).menu_state.open_submenu.map(|v| v.0) != Some(sub)
                || wb.read(app).menu_state.native_submenu_generation != sub_generation
            {
                return;
            }
            use gpui::popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions};
            let options = |kind| {
                workbench_popup_options(
                    surface_bounds,
                    kind,
                    WindowBackgroundAppearance::Transparent,
                )
            };
            let anchored = WindowKind::AnchoredPopup(PopupOptions {
                parent: popup_parent,
                anchor_rect: anchor,
                anchor: PopupAnchor::TopRight,
                gravity: PopupGravity::BottomRight,
                constraint_adjustment: PopupConstraintAdjustment::empty(),
                offset: point(px(0.0), px(-MENU_SUBMENU_RAISE) - inset),
                grab: false,
            });
            let open = |app: &mut App, opts| {
                let parent = wb.clone();
                app.open_window(opts, move |_, pcx| {
                    pcx.new(|cx| {
                        cx.observe(&parent, |_, _, cx| cx.notify()).detach();
                        NativeTopMenuWindow {
                            workbench: parent.downgrade(),
                            parent_window,
                            menu,
                            generation,
                            submenu: Some((sub, sub_generation)),
                        }
                    })
                })
            };
            let _ = open(app, options(anchored)).or_else(|_| open(app, options(WindowKind::PopUp)));
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) struct FocusButtonColors {
    base: ColorRgba,
    hover: ColorRgba,
    pressed: ColorRgba,
    ink: ColorRgba,
    hover_ink: ColorRgba,
}

/// A selected focus button keeps its accent and matching foreground on every pointer state.
pub(in crate::shell) fn focus_button_colors(
    ui: &UiTokens,
    accent: ColorRgba,
    selected: bool,
) -> FocusButtonColors {
    if selected {
        FocusButtonColors {
            base: accent,
            hover: ui.primary_button_hover_bg,
            pressed: accent,
            ink: ui.primary_button_ink,
            hover_ink: ui.primary_button_ink,
        }
    } else {
        FocusButtonColors {
            base: ColorRgba::rgba(0x00000000),
            hover: ui.hover,
            pressed: ui.active,
            ink: ui.menu_item_ink,
            hover_ink: ui.ink,
        }
    }
}

// Shape with the same font and size used by the rendered menu, including fallback glyphs.
pub(in crate::shell) fn menu_text_width(
    window: &Window,
    text: &str,
    family: SharedString,
    size: f32,
) -> f32 {
    text.lines()
        .map(|line| {
            let run = TextRun {
                len: line.len(),
                font: gpui::font(family.clone()),
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(SharedString::from(line.to_owned()), px(size), &[run], None)
                .width()
                / px(1.0)
        })
        .fold(0.0, f32::max)
}

pub(in crate::shell) fn top_menu_left(widths: &[f32; 6], index: usize) -> f32 {
    MENU_BAR_LEFT + widths[..index].iter().sum::<f32>() + index as f32 * MENU_BAR_GAP
}

/// Terminal tab context menu rows shared by the in-window and native popups.
pub(in crate::shell) fn terminal_tab_context_rows(
    can_restore: bool,
    can_move: bool,
) -> [(usize, Option<IconName>, &'static str, &'static str, bool); 10] {
    [
        (0, Some(IconName::Rename), "Rename tab…", "", true),
        (1, None, "Restore default name", "", can_restore),
        (
            2,
            Some(IconName::SplitRow),
            "Split Left / Right",
            "Ctrl+B %",
            true,
        ),
        (
            3,
            Some(IconName::SplitColumn),
            "Split Top / Bottom",
            "Ctrl+B \"",
            true,
        ),
        (4, None, "Move Tab to New Pane", "Ctrl+B !", can_move),
        (5, Some(IconName::Refresh), "Reconnect", "", true),
        (6, Some(IconName::Unplug), "Disconnect", "", true),
        (7, Some(IconName::Close), "Close tab", "Ctrl+Shift+W", true),
        (8, None, "Close other tabs", "", can_move),
        (9, None, "Close all tabs", "", true),
    ]
}

/// A menu row with the separator that precedes it, if any.
pub(in crate::shell) fn menu_entry(
    separator_before: bool,
    row: impl IntoElement,
    ui: &UiTokens,
) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .when(separator_before, |el| el.child(create_menu_separator(ui)))
        .child(row)
}

/// Rows of the terminal tab context menu; `on_click` builds each enabled row's handler.
pub(in crate::shell) fn terminal_tab_menu_entries<L>(
    id: &'static str,
    can_restore: bool,
    can_move: bool,
    ui: &UiTokens,
    on_click: impl Fn(usize) -> L,
) -> Vec<gpui::Div>
where
    L: Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
{
    terminal_tab_context_rows(can_restore, can_move)
        .into_iter()
        .map(|(action, icon, label, hint, enabled)| {
            let row = tab_menu_row((id, action), icon, label, hint, enabled, ui)
                .when(enabled, |el| el.on_click(on_click(action)));
            menu_entry(matches!(action, 2 | 5 | 7), row, ui)
        })
        .collect()
}

/// Rows of the terminal text context menu; `on_click` builds each enabled row's handler.
pub(in crate::shell) fn terminal_text_menu_entries<L>(
    id: &'static str,
    selected: bool,
    has_line: bool,
    ui: &UiTokens,
    on_click: impl Fn(usize) -> L,
) -> Vec<gpui::Div>
where
    L: Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
{
    terminal_text_context_rows(selected, has_line)
        .into_iter()
        .map(|item| {
            let row = term_ui::create_icon_menu_row(
                (id, item.action),
                item.icon,
                i18n(item.label),
                item.hint,
                item.enabled,
                ui,
            )
            .when(item.enabled, |el| el.on_click(on_click(item.action)));
            menu_entry(item.separator_before, row, ui)
        })
        .collect()
}

/// Shared chrome for a pane-switch row: 14x14 check slot (6x6 `menu_check`
/// dot) plus a plain label. Callers chain padding/`.on_click(...)`.
pub(in crate::shell) fn pane_switch_row(
    id: (&'static str, usize),
    checked: bool,
    label: gpui::SharedString,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    create_menu_row(id, gpui::transparent_black())
        .gap(px(8.0))
        .cursor_pointer()
        .hover(|s| s.bg(to_hsla(ui.menu_hover)))
        .child(
            div()
                .w(px(14.0))
                .h(px(14.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .when(checked, |slot| {
                    slot.child(div().w(px(6.0)).h(px(6.0)).bg(to_hsla(ui.menu_check)))
                }),
        )
        .child(
            div()
                .text_size(term_ui::ui_text_size(11.5))
                .text_color(to_hsla(ui.ink))
                .child(label),
        )
}

/// Shared chrome for a tab-style context-menu row: optional icon slot, label
/// and hint; disabled rows dim to `stepper_disabled`. Callers chain
/// `.on_click(...)` and wrap separators.
pub(in crate::shell) fn tab_menu_row(
    id: (&'static str, usize),
    icon: Option<IconName>,
    label: &'static str,
    hint: &'static str,
    enabled: bool,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    let color = if enabled { ui.ink } else { ui.stepper_disabled };
    let muted = if enabled {
        ui.muted
    } else {
        ui.stepper_disabled
    };
    create_menu_row(id, gpui::transparent_black())
        .pr(px(10.0))
        .gap(px(8.0))
        .when(enabled, |el| {
            el.cursor_pointer()
                .hover(|style| style.bg(to_hsla(ui.menu_hover)))
        })
        .child(
            div()
                .w(px(14.0))
                .flex_shrink_0()
                .when_some(icon, |el, icon| {
                    el.child(create_icon(icon, 14.0, to_hsla(muted)))
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(term_ui::ui_text_size(12.0))
                .text_color(to_hsla(color))
                .child(i18n(label)),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_size(term_ui::ui_text_size(11.0))
                .text_color(to_hsla(muted))
                .child(hint),
        )
}

pub(in crate::shell) fn popup_menu_height(rows: usize, separators: usize) -> f32 {
    term_ui::create_menu_panel_height(rows, separators)
}

pub(in crate::shell) fn popup_menu_height_at_scale(
    rows: usize,
    separators: usize,
    scale: f32,
) -> f32 {
    term_ui::create_menu_panel_height_at_scale(rows, separators, scale)
}

pub(in crate::shell) fn top_menu_height_at_scale(rows: &[TopMenuRow], scale: f32) -> f32 {
    let count = rows
        .iter()
        .filter(|row| matches!(row, TopMenuRow::Item { .. }))
        .count();
    popup_menu_height_at_scale(count, rows.len() - count, scale)
}

#[cfg(test)]
pub(in crate::shell) fn top_menu_height(rows: &[TopMenuRow]) -> f32 {
    let count = rows
        .iter()
        .filter(|row| matches!(row, TopMenuRow::Item { .. }))
        .count();
    popup_menu_height(count, rows.len() - count)
}

pub(in crate::shell) fn terminal_text_context_rows(
    selected: bool,
    line: bool,
) -> [TerminalTextMenuRow; 16] {
    use IconName as I;
    [
        (0, Some(I::Copy), "Copy", "Ctrl+Shift+C", selected, false),
        (1, None, "Paste", "Ctrl+Shift+V", true, false),
        (2, None, "Paste Selection", "", selected, false),
        (3, None, "Copy Line", "", line, false),
        (4, None, "Select All", "", true, false),
        (6, Some(I::Search), "Find…", "Ctrl+F", true, false),
        (
            7,
            Some(I::Trash),
            "Clear Scrollback",
            "Ctrl+Shift+L",
            true,
            true,
        ),
        (
            5,
            Some(I::Send),
            "Send Selection to Sender",
            "",
            selected,
            true,
        ),
        (8, None, "Save Selection As…", "", selected, false),
        (9, Some(I::Save), "Save Output As…", "", true, false),
        (10, None, "Save Output As ANSI…", "", true, false),
        (11, None, "Duplicate Session", "", true, true),
        (12, Some(I::Refresh), "Reconnect Session", "", true, false),
        (13, Some(I::Unplug), "Disconnect Session", "", true, false),
        (
            14,
            Some(I::SplitRow),
            "Split Left / Right",
            "Ctrl+B %",
            true,
            true,
        ),
        (
            15,
            Some(I::SplitColumn),
            "Split Top / Bottom",
            "Ctrl+B \"",
            true,
            false,
        ),
    ]
    .map(
        |(action, icon, label, hint, enabled, separator_before)| TerminalTextMenuRow {
            action,
            icon,
            label,
            hint,
            enabled,
            separator_before,
        },
    )
}

pub(in crate::shell) fn terminal_text_context_height() -> f32 {
    let rows = terminal_text_context_rows(true, true);
    popup_menu_height(
        rows.len(),
        rows.iter().filter(|row| row.separator_before).count(),
    )
}

// Size from shaped localized labels and shortcuts, with room for the icon column.
pub(in crate::shell) fn terminal_text_context_width(window: &Window) -> f32 {
    let family = Workbench::ui_font_family(window);
    terminal_text_context_rows(true, true)
        .iter()
        .map(|row| {
            menu_text_width(
                window,
                i18n(row.label),
                family.clone(),
                term_ui::ui_text_size(12.0) / px(1.0),
            ) + menu_text_width(
                window,
                row.hint,
                family.clone(),
                term_ui::ui_text_size(11.0) / px(1.0),
            ) + 48.0 // outer border, padding, icon slot, and shortcut gap
        })
        .fold(240.0_f32, f32::max)
        .ceil()
}

/// Clear only the prefix event itself; later status messages must survive cancellation.
pub(in crate::shell) fn clear_shortcut_status(message: &mut String) {
    if message == "Ctrl+B" {
        message.clear();
    }
}

#[cfg(test)]
mod focus_button_tests {
    use super::*;

    fn contrast(a: ColorRgba, b: ColorRgba) -> f32 {
        fn luminance(c: ColorRgba) -> f32 {
            let channel = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
        }
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn selected_focus_button_remains_distinct_and_legible_when_hovered_and_pressed() {
        for mode in MetroThemeMode::ALL {
            let theme = MetroTheme::for_mode(mode);
            let ui = &theme.ui;
            let accent = ui.session_tab_top_accent.unwrap_or(ui.primary_button_bg);
            let selected = focus_button_colors(ui, accent, true);
            assert_eq!(selected.base, accent);
            assert_eq!(selected.hover, ui.primary_button_hover_bg);
            assert_ne!(
                selected.hover, selected.base,
                "{mode:?} hover needs feedback"
            );
            assert_eq!(selected.pressed, accent);
            assert_eq!(selected.hover_ink, selected.ink);
            for background in [selected.base, selected.hover, selected.pressed] {
                assert!(
                    contrast(selected.ink, background) >= 4.5,
                    "{mode:?} low focus-button contrast"
                );
            }
            let normal = focus_button_colors(ui, accent, false);
            assert_eq!(normal.base.a, 0);
            assert_eq!(normal.hover, ui.hover);
            assert_eq!(normal.pressed, ui.active);
            assert_eq!(normal.ink, ui.menu_item_ink);
            assert_eq!(normal.hover_ink, ui.ink);
        }
    }
}
