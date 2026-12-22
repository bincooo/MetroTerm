//! Compact menu building blocks; routing, placement and state remain with callers.
use crate::{IconName, create_icon, to_hsla};
use gpui::prelude::FluentBuilder;
use gpui::{
    BoxShadow, ElementId, Hsla, InteractiveElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, point, px,
};
use term_theme::UiTokens;

/// Height shared by top-menu and contextual-menu option rows.
pub const METRO_MENU_ROW_HEIGHT: f32 = 31.0;
/// Height consumed by a one-pixel divider with symmetric vertical margins.
pub const METRO_MENU_SEPARATOR_HEIGHT: f32 = 9.0;
/// Icon size used by compact context menu rows, matching other workbench menus.
pub const METRO_MENU_ICON_SIZE: f32 = 14.0;
/// Vertical space inside the common bordered menu surface.
pub const METRO_MENU_PANEL_PADDING: f32 = 4.0;
/// Height of the common one-pixel frame on each side.
pub const METRO_MENU_PANEL_BORDER: f32 = 1.0;

/// Natural visible panel height, including its frame and symmetric padding.
/// Popup placement and the rendered panel must use the same geometry.
#[must_use]
pub fn create_menu_panel_height(rows: usize, separators: usize) -> f32 {
    rows as f32 * METRO_MENU_ROW_HEIGHT
        + separators as f32 * METRO_MENU_SEPARATOR_HEIGHT
        + 2.0 * (METRO_MENU_PANEL_PADDING + METRO_MENU_PANEL_BORDER)
}

/// Match GPUI's per-length device-pixel rounding when sizing a fixed popup.
/// Rounding the sum instead accumulates an error for each row and separator.
#[must_use]
pub fn create_menu_panel_height_at_scale(rows: usize, separators: usize, scale: f32) -> f32 {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let device = |length: f32| (length * scale - 0.5).ceil();
    let border = device(METRO_MENU_PANEL_BORDER).max(1.0);
    let separator = device(1.0) + 2.0 * device((METRO_MENU_SEPARATOR_HEIGHT - 1.0) / 2.0);
    (rows as f32 * device(METRO_MENU_ROW_HEIGHT)
        + separators as f32 * separator
        + 2.0 * (device(METRO_MENU_PANEL_PADDING) + border))
        / scale
}

/// Space required on every side of the compact popup shadow, in logical pixels.
/// Allocate this space inside a transparent surface so the fade is not clipped.
pub const METRO_POPUP_SHADOW_INSET: f32 = 20.0;

/// Theme-aware shadow for compact detached menus.
#[must_use]
pub fn create_popup_shadow(ui: &UiTokens) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: to_hsla(ui.menu_shadow),
        offset: point(px(0.0), px(2.0)),
        blur_radius: px(6.0),
        spread_radius: px(0.0),
        inset: false,
    }]
}

/// Floating menu drop shadow matching `--menu-shadow`.
#[must_use]
pub fn create_floating_menu_shadows(ui: &UiTokens) -> Vec<BoxShadow> {
    let primary = ui.menu_shadow;
    let contact = ui.menu_shadow.with_alpha((ui.menu_shadow.a / 2).max(16));
    vec![
        BoxShadow {
            color: to_hsla(primary),
            offset: point(px(0.0), px(6.0)),
            blur_radius: px(18.0),
            spread_radius: px(0.0),
            inset: false,
        },
        BoxShadow {
            color: to_hsla(contact),
            offset: point(px(0.0), px(2.0)),
            blur_radius: px(6.0),
            spread_radius: px(0.0),
            inset: false,
        },
    ]
}

/// Positioned in-window menu surface anchored at content-relative `x`/`y`.
/// Callers add click-away guards and rows.
pub fn create_positioned_menu_panel(
    id: impl Into<ElementId>,
    ui: &UiTokens,
    x: f32,
    y: f32,
    width: f32,
) -> gpui::Stateful<gpui::Div> {
    create_menu_panel(id, ui)
        .occlude()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(width))
        .shadow(create_floating_menu_shadows(ui))
}

/// Full-surface menu panel inside a detached native popup window.
pub fn create_native_menu_panel(
    id: impl Into<ElementId>,
    ui: &UiTokens,
    font_family: SharedString,
) -> gpui::Stateful<gpui::Div> {
    create_menu_panel(id, ui)
        .size_full()
        .font_family(font_family)
}

/// A compact, symmetric menu fade. The centered layer makes the left and top
/// edges legible even on a background close to the menu's own color.
#[must_use]
pub fn create_compact_menu_shadow(ui: &UiTokens) -> Vec<BoxShadow> {
    let mut shadows = crate::create_compact_popup_shadow(ui);
    shadows.push(BoxShadow {
        color: to_hsla(ui.menu_shadow).opacity(0.75),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(1.5),
        spread_radius: px(0.0),
        inset: false,
    });
    shadows
}

/// Shared menu surface; callers supply placement, sizing, shadow and behavior.
pub fn create_menu_panel(id: impl Into<ElementId>, ui: &UiTokens) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .bg(to_hsla(ui.menu_bg))
        .border_1()
        .border_color(to_hsla(ui.menu_line))
        .py(px(METRO_MENU_PANEL_PADDING))
        .flex()
        .flex_col()
}

/// Empty, square menu row shell. Callers provide content, state and actions.
pub fn create_menu_row(id: impl Into<ElementId>, background: Hsla) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(METRO_MENU_ROW_HEIGHT))
        .flex_shrink_0()
        .relative()
        .pl(px(10.0))
        .pr(px(8.0))
        // Counter the font's optical baseline bias without shifting the row hitbox.
        .pt(px(2.0))
        .bg(background)
        .flex()
        .items_center()
}

/// Scrollable menu contents. Place this inside the menu panel's border and
/// vertical padding so the panel edges remain fixed while options scroll.
pub fn create_menu_scroll_content(id: impl Into<ElementId>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
}

/// A menu option with a reserved icon column and right-aligned shortcut.
/// The caller owns activation, dismissal, and keyboard behavior.
pub fn create_icon_menu_row(
    id: impl Into<ElementId>,
    icon: Option<IconName>,
    label: impl Into<SharedString>,
    shortcut: impl Into<SharedString>,
    enabled: bool,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    let ink = to_hsla(if enabled { ui.ink } else { ui.stepper_disabled });
    let secondary = to_hsla(if enabled {
        ui.muted
    } else {
        ui.stepper_disabled
    });
    create_menu_row(id, gpui::transparent_black())
        .gap(px(6.0))
        .when(enabled, |row| {
            row.cursor_pointer()
                .hover(|style| style.bg(to_hsla(ui.menu_hover)))
        })
        .child(
            div()
                .w(px(16.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .when_some(icon, |slot, icon| {
                    slot.child(create_icon(icon, METRO_MENU_ICON_SIZE, secondary))
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(crate::ui_text_size(12.0))
                .text_color(ink)
                .child(label.into()),
        )
        .child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_size(crate::ui_text_size(11.0))
                .text_color(secondary)
                .child(shortcut.into()),
        )
}

/// Compact, square, theme-aware drag preview for tree and list items.
pub fn create_drag_preview(
    label: impl Into<SharedString>,
    icon: IconName,
    ui: &UiTokens,
) -> gpui::Div {
    div()
        .h(px(22.0))
        .px(px(8.0))
        .border_1()
        .border_color(to_hsla(ui.menu_line))
        .bg(to_hsla(ui.menu_bg))
        .text_color(to_hsla(ui.ink))
        .text_size(crate::ui_text_size(12.0))
        .shadow(vec![BoxShadow {
            color: to_hsla(ui.menu_shadow),
            offset: point(px(0.0), px(3.0)),
            blur_radius: px(8.0),
            spread_radius: px(0.0),
            inset: false,
        }])
        .flex()
        .items_center()
        .gap(px(6.0))
        .whitespace_nowrap()
        .child(create_icon(icon, 14.0, to_hsla(ui.muted)))
        .child(label.into())
}

/// Horizontal divider with the same rhythm as the top-menu geometry.
pub fn create_menu_separator(ui: &UiTokens) -> gpui::Div {
    div()
        .w_full()
        .h(px(1.0))
        .flex_shrink_0()
        .my(px((METRO_MENU_SEPARATOR_HEIGHT - 1.0) / 2.0))
        .bg(to_hsla(ui.menu_line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_theme::{MetroTheme, MetroThemeMode};

    #[test]
    fn popup_shadow_fits_its_transparent_inset_for_all_themes() {
        for mode in MetroThemeMode::ALL {
            let ui = MetroTheme::for_mode(mode).ui;
            let shadows = create_popup_shadow(&ui);
            let shadow = &shadows[0];
            assert!(shadow.blur_radius * 3.0 + shadow.offset.y <= px(METRO_POPUP_SHADOW_INSET));
            assert!(shadow.color.a > 0.0);
            assert!(!shadow.inset);
        }
    }

    #[test]
    fn compact_menu_shadow_has_a_centered_layer_and_fits_every_edge() {
        for mode in MetroThemeMode::ALL {
            let ui = MetroTheme::for_mode(mode).ui;
            let shadows = create_compact_menu_shadow(&ui);
            assert_eq!(shadows.len(), 2);
            assert_eq!(shadows[1].offset, point(px(0.0), px(0.0)));
            for shadow in shadows {
                assert!(shadow.color.a > 0.0);
                assert!(
                    shadow.blur_radius * 3.0 + shadow.offset.y
                        <= px(crate::METRO_COMPACT_SHADOW_INSET)
                );
                assert!(shadow.blur_radius * 3.0 <= px(crate::METRO_COMPACT_SHADOW_INSET));
            }
        }
    }

    #[test]
    fn scrollable_menu_content_can_shrink_without_own_padding() {
        let mut content = create_menu_scroll_content("scroll-test");
        let style = content.style();
        assert_eq!(style.flex_grow, Some(1.0));
        assert_eq!(style.min_size.height, Some(px(0.0).into()));
        assert!(style.padding.top.is_none());
        assert!(style.padding.bottom.is_none());
    }

    #[test]
    fn menu_height_includes_both_equal_insets_and_dividers() {
        assert_eq!(create_menu_panel_height(0, 0), 10.0);
        assert_eq!(
            create_menu_panel_height_at_scale(13, 6, 1.0),
            create_menu_panel_height(13, 6)
        );
        // 31px rows and 1+4+4px separators are rounded independently.
        assert_eq!(
            create_menu_panel_height_at_scale(13, 6, 1.1),
            (13.0 * 34.0 + 6.0 * 9.0 + 2.0 * 5.0) / 1.1
        );
        assert_eq!(create_menu_panel_height(3, 1), 3.0 * 31.0 + 9.0 + 10.0);
        assert_eq!(
            create_menu_panel_height(12, 3),
            12.0 * 31.0 + 3.0 * 9.0 + 10.0
        );
    }

    #[test]
    fn row_and_separator_keep_compact_square_geometry_in_every_theme() {
        assert_eq!(METRO_MENU_ROW_HEIGHT, 31.0);
        assert_eq!(METRO_MENU_SEPARATOR_HEIGHT, 9.0);
        for mode in MetroThemeMode::ALL {
            let ui = MetroTheme::for_mode(mode).ui;
            let mut row = create_menu_row("test-row", to_hsla(ui.menu_bg));
            assert_eq!(
                row.style().size.height,
                Some(px(METRO_MENU_ROW_HEIGHT).into())
            );
            assert!(row.style().corner_radii.top_left.is_none());
            assert_eq!(row.style().padding.top, Some(px(2.0).into()));
            let mut panel = create_menu_panel("test-panel", &ui);
            assert_eq!(
                panel.style().padding.top,
                Some(px(METRO_MENU_PANEL_PADDING).into())
            );
            assert_eq!(
                panel.style().padding.bottom,
                Some(px(METRO_MENU_PANEL_PADDING).into())
            );
            let mut divider = create_menu_separator(&ui);
            assert_eq!(divider.style().size.height, Some(px(1.0).into()));
        }
    }
}

#[cfg(test)]
mod panel_chrome_tests {
    use super::*;
    use term_theme::{MetroTheme, MetroThemeMode};

    #[test]
    fn floating_menu_shadows_and_positioned_panel_keep_shared_geometry() {
        for mode in MetroThemeMode::ALL {
            let ui = MetroTheme::for_mode(mode).ui;
            assert_eq!(create_floating_menu_shadows(&ui).len(), 2);

            let mut panel = create_positioned_menu_panel("positioned-test", &ui, 12.0, 34.0, 196.0);
            let style = panel.style();
            assert_eq!(style.position, Some(gpui::Position::Absolute));
            assert_eq!(style.size.width, Some(px(196.0).into()));
        }
    }

    #[test]
    fn native_menu_panel_fills_the_popup_window() {
        let ui = MetroTheme::for_mode(MetroThemeMode::Dark).ui;
        let mut panel =
            create_native_menu_panel("native-test", &ui, SharedString::from("Test Sans"));
        assert!(panel.style().size.width.is_some());
        assert!(panel.style().size.height.is_some());
    }
}
