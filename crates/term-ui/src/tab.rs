//! Shared Metro tab chrome for dock-panel and terminal-pane tab strips.
//!
//! Drag routing, activation and close semantics stay with the callers; this
//! module owns the visual language: a full-height strip with an optional soft
//! rule, selection backgrounds, title ink and the selected-tab close box.

use gpui::{
    Div, ElementId, Hsla, InteractiveElement, ParentElement, Pixels, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use term_theme::UiTokens;

use crate::icon::{IconName, create_icon};
use crate::to_hsla;
use crate::tooltip::with_metro_tooltip;

/// Tab strip container chrome: full width, fixed height, optional bottom rule.
pub fn create_tab_bar(
    id: impl Into<ElementId>,
    height: f32,
    background: Hsla,
    rule: Option<Hsla>,
) -> gpui::Stateful<Div> {
    let bar = div()
        .id(id)
        .h(px(height))
        .w_full()
        .bg(background)
        .flex()
        .items_center();
    match rule {
        Some(color) => bar.border_b_1().border_color(color),
        None => bar,
    }
}

/// One tab item's base chrome: full height, selection background, pointer.
pub fn create_tab_item(
    id: impl Into<ElementId>,
    selected: bool,
    active_bg: Hsla,
    inactive_bg: Hsla,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .h_full()
        .flex()
        .items_center()
        .cursor_pointer()
        .bg(if selected { active_bg } else { inactive_bg })
}

/// Tab title label with selection-aware ink, vertically centered in its full-height slot.
pub fn create_tab_title(
    text: impl Into<SharedString>,
    selected: bool,
    selected_ink: Hsla,
    normal_ink: Hsla,
    text_size: Pixels,
) -> Div {
    let text: SharedString = text.into();
    div()
        .h_full()
        .flex()
        .flex_col()
        .justify_center()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(text_size)
        .text_color(if selected { selected_ink } else { normal_ink })
        .child(text)
}

/// Close box shown inside the selected tab. Callers chain `.on_click(...)`
/// and any mouse guards the strip needs.
pub fn create_tab_close_button(
    id: impl Into<ElementId>,
    tip: impl Into<SharedString>,
    ui: &UiTokens,
    box_size: f32,
    icon_size: f32,
) -> gpui::Stateful<Div> {
    with_metro_tooltip(
        div()
            .id(id)
            .w(px(box_size))
            .h(px(box_size))
            .flex()
            .items_center()
            .justify_center()
            .hover(|s| s.bg(to_hsla(ui.hover)))
            .active(|s| s.bg(to_hsla(ui.active)))
            .child(create_icon(IconName::Close, icon_size, to_hsla(ui.muted))),
        tip,
        ui,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{FlexDirection, JustifyContent};
    use term_theme::{MetroTheme, MetroThemeMode};

    #[test]
    fn tab_title_centers_text_vertically_in_its_full_height_slot() {
        let ui = MetroTheme::for_mode(MetroThemeMode::Dark).ui;
        let mut title = create_tab_title(
            "Session",
            true,
            to_hsla(ui.ink),
            to_hsla(ui.muted),
            px(12.0),
        );
        let style = title.style();
        assert_eq!(style.flex_direction, Some(FlexDirection::Column));
        assert_eq!(style.justify_content, Some(JustifyContent::Center));
    }
}
