//! Reusable, empty dialog layout primitives. Callers own content and actions.
use crate::{IconName, create_icon, to_hsla, ui_text_size};
use gpui::{
    ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, WindowControlArea, div, px,
};
use metroterm_theme::UiTokens;

/// Bordered session summary row: icon + name on the left, detail on the right.
pub fn create_info_row(ui: &UiTokens, icon: IconName, name: &str, detail: &str) -> gpui::Div {
    div()
        .w_full()
        .h(px(28.0))
        .px(px(10.0))
        .border_1()
        .border_color(to_hsla(ui.control_line))
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(create_icon(icon, 14.0, to_hsla(ui.muted)))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(ui_text_size(12.0))
                .text_color(to_hsla(ui.ink))
                .child(name.to_owned()),
        )
        .child(div().flex_1())
        .child(
            div()
                .flex_shrink_0()
                .text_size(ui_text_size(11.0))
                .text_color(to_hsla(ui.muted))
                .child(detail.to_owned()),
        )
}

// Shared styling only: embedded and native headers retain different hit targets.
fn dialog_titlebar_style<E: Styled>(el: E, ui: &UiTokens) -> E {
    el.h(px(crate::METRO_DIALOG_TITLE_HEIGHT))
        .w_full()
        .flex_shrink_0()
        // Keep the category/title close to the left edge; only a small inset.
        .pl(px(8.0))
        .bg(to_hsla(ui.dialog_title_bg))
        .border_b_1()
        .border_color(to_hsla(ui.line))
        .flex()
        .items_center()
        .justify_between()
}

fn dialog_category(ui: &UiTokens, category: impl Into<SharedString>) -> gpui::Div {
    div()
        .px(px(4.0))
        .py(px(2.0))
        .bg(to_hsla(ui.dialog_category_bg))
        .text_size(crate::ui_text_size(11.0))
        .text_color(to_hsla(ui.dialog_category_ink))
        .child(category.into().to_uppercase())
}

/// A title area with native window dragging and a caller-supplied close control.
pub fn create_dialog_titlebar(
    ui: &UiTokens,
    _accent: Hsla,
    category: impl Into<SharedString>,
    title: impl Into<SharedString>,
    close: impl IntoElement,
) -> gpui::Stateful<gpui::Div> {
    dialog_titlebar_style(div().id("dialog-window-titlebar"), ui)
        .child(
            div()
                .id("dialog-window-drag-region")
                .window_control_area(WindowControlArea::Drag)
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .text_size(crate::ui_text_size(12.0))
                .text_color(to_hsla(ui.dialog_title_ink))
                .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                    window.start_window_move()
                })
                .gap(px(crate::METRO_SPACE_RELATED))
                .child(dialog_category(ui, category))
                .child(
                    div()
                        .font_weight(gpui::FontWeight::BOLD)
                        .child(title.into().to_uppercase()),
                ),
        )
        .child(close)
}

/// An empty flexible body that can contain a scrolling region and a footer.
pub fn create_dialog_body() -> gpui::Div {
    div().flex_1().min_h_0().flex().flex_col()
}
/// Empty content viewport; add scrolling content and, optionally, a scrollbar overlay.
pub fn create_dialog_content() -> gpui::Div {
    div().relative().flex_1().min_h_0()
}
/// Empty scrollable form area. The caller attaches scroll state and form elements.
pub fn create_dialog_scroll_content(id: impl Into<ElementId>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size_full()
        .overflow_y_scroll()
        .restrict_scroll_to_axis()
        .px(px(crate::METRO_DIALOG_HORIZONTAL_INSET))
        .pt(px(16.0))
        .pb(px(16.0))
        .flex()
        .flex_col()
        .gap(px(crate::METRO_SPACE_GROUP))
}
/// Empty fixed footer; callers supply their own buttons and handlers.
pub fn create_dialog_footer(ui: &UiTokens) -> gpui::Div {
    div()
        .h(px(crate::METRO_DIALOG_FOOTER_HEIGHT))
        .flex_shrink_0()
        .px(px(crate::METRO_DIALOG_HORIZONTAL_INSET))
        .border_t_1()
        .border_color(to_hsla(ui.line))
        .bg(to_hsla(ui.pane_title_bg))
        .flex()
        .items_center()
        .justify_end()
        .gap(px(crate::METRO_SPACE_RELATED))
}

/// Header for an in-window dialog; deliberately does not drag the OS window.
pub fn create_dialog_embedded_titlebar(
    ui: &UiTokens,
    category: impl Into<SharedString>,
    title: impl Into<SharedString>,
    close: impl IntoElement,
) -> gpui::Div {
    dialog_titlebar_style(div(), ui)
        .child(
            div()
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .gap(px(crate::METRO_SPACE_RELATED))
                .text_size(crate::ui_text_size(12.0))
                .text_color(to_hsla(ui.dialog_title_ink))
                .child(dialog_category(ui, category))
                .child(
                    div()
                        .font_weight(gpui::FontWeight::BOLD)
                        .child(title.into().to_uppercase()),
                ),
        )
        .child(close)
}
/// Insets used by non-scrolling dialog bodies.
pub fn create_dialog_padded_content() -> gpui::Div {
    div()
        .w_full()
        .px(px(crate::METRO_DIALOG_HORIZONTAL_INSET))
        .py(px(16.0))
        .flex()
        .flex_col()
        .gap(px(crate::METRO_SPACE_GROUP))
}

/// Shared dialog surface; interaction and contents are supplied by the caller.
pub fn dialog_surface<E: Styled>(el: E, ui: &UiTokens) -> E {
    let colors = crate::MetroDesignColors::from_ui(ui);
    el.relative()
        .size_full()
        .bg(to_hsla(colors.surface_overlay))
        .flex()
        .flex_col()
        .overflow_hidden()
}

/// Border overlay used by desktop dialog windows.
pub fn dialog_border(ui: &UiTokens) -> gpui::Div {
    let colors = crate::MetroDesignColors::from_ui(ui);
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .border_1()
        .border_color(to_hsla(colors.border_window))
}

#[cfg(test)]
mod tests {
    use super::*;
    use metroterm_theme::{ColorRgba, MetroTheme, MetroThemeMode};

    #[test]
    fn dialog_headers_use_reference_palette_for_all_themes() {
        let expected = [
            (
                MetroThemeMode::Light,
                0xf0f0f0,
                0x3a3a3a,
                0xffffff,
                0x1e1e1e,
            ),
            (MetroThemeMode::Dark, 0x292929, 0xd0d0d0, 0x111111, 0xdedede),
            (MetroThemeMode::Gold, 0x221f25, 0xb39557, 0x1a1516, 0xc5af7e),
        ];
        for (mode, surface, badge, badge_text, title_text) in expected {
            let ui = MetroTheme::for_mode(mode).ui;
            assert_eq!(ui.dialog_title_bg, ColorRgba::rgb(surface));
            assert_eq!(ui.dialog_category_bg, ColorRgba::rgb(badge));
            assert_eq!(ui.dialog_category_ink, ColorRgba::rgb(badge_text));
            assert_eq!(ui.dialog_title_ink, ColorRgba::rgb(title_text));
            let mut header = dialog_titlebar_style(div(), &ui);
            assert_eq!(header.style().size.height, Some(px(30.0).into()));
            assert_eq!(
                header.style().background,
                Some(to_hsla(ui.dialog_title_bg).into())
            );
            let mut category = dialog_category(&ui, "Session");
            assert_eq!(category.style().padding.left, Some(px(4.0).into()));
            assert_eq!(category.style().padding.right, Some(px(4.0).into()));
            assert_eq!(category.style().padding.top, Some(px(2.0).into()));
            assert_eq!(category.style().padding.bottom, Some(px(2.0).into()));
            assert_eq!(
                category.style().background,
                Some(to_hsla(ui.dialog_category_bg).into())
            );
            assert_eq!(
                category.style().text.color,
                Some(to_hsla(ui.dialog_category_ink))
            );
        }
    }

    #[test]
    fn info_row_returns_a_div() {
        let ui = metroterm_theme::MetroTheme::for_mode(metroterm_theme::MetroThemeMode::Dark).ui;
        let _: gpui::Div = create_info_row(&ui, IconName::Server, "Host", "user@example");
    }
}
