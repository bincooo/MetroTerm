//! Shared dock-panel chrome shells. Business state, actions and translations
//! stay with callers.
use crate::{IconName, create_icon, to_hsla};
use gpui::{Div, ElementId, Hsla, InteractiveElement, Stateful, Styled, div, px};
use term_theme::UiTokens;

/// Inner padding of a dock panel's filter bar.
pub const PANEL_FILTER_BAR_PADDING: f32 = 6.0;
/// Height of the filter input container shared by dock panels.
pub const PANEL_FILTER_INPUT_HEIGHT: f32 = 26.0;
/// Size of the trailing filter glyph.
pub const PANEL_FILTER_ICON_SIZE: f32 = 14.5;

/// Outer bar shell for a dock panel's filter row.
pub fn create_panel_filter_bar(ui: &UiTokens) -> Div {
    div()
        .p(px(PANEL_FILTER_BAR_PADDING))
        .border_b_1()
        .border_color(to_hsla(ui.line_soft))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(4.0))
}

/// Styled filter input container shared by dock panels. Callers attach click
/// handling, IME anchor, edit content and trailing controls.
pub fn create_panel_filter_input(
    id: impl Into<ElementId>,
    ui: &UiTokens,
    focused: bool,
) -> Stateful<Div> {
    let focus = to_hsla(ui.control_focus);
    div()
        .id(id)
        .relative()
        .flex_1()
        .h(px(PANEL_FILTER_INPUT_HEIGHT))
        .px(px(8.0))
        .bg(to_hsla(ui.filter_bg))
        .border_1()
        .border_color(if focused {
            focus
        } else {
            to_hsla(ui.filter_line)
        })
        .hover(move |s| s.border_color(focus).bg(to_hsla(ui.control_hover)))
        .flex()
        .items_center()
        .justify_between()
        .cursor_text()
}

/// Filter glyph shown at the trailing edge of a filter input; highlights when
/// the filter is active.
pub fn create_panel_filter_indicator(ui: &UiTokens, active: bool, active_color: Hsla) -> gpui::Svg {
    create_icon(
        IconName::Filter,
        PANEL_FILTER_ICON_SIZE,
        if active {
            active_color
        } else {
            to_hsla(ui.muted)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_theme::{MetroTheme, MetroThemeMode};

    #[test]
    fn filter_bar_shells_keep_compact_metrics_in_every_theme() {
        for mode in MetroThemeMode::ALL {
            let ui = MetroTheme::for_mode(mode).ui;
            let mut bar = create_panel_filter_bar(&ui);
            assert_eq!(
                bar.style().padding.left,
                Some(px(PANEL_FILTER_BAR_PADDING).into())
            );
            assert_eq!(
                bar.style().padding.top,
                Some(px(PANEL_FILTER_BAR_PADDING).into())
            );

            let mut input = create_panel_filter_input("filter-test", &ui, false);
            assert_eq!(
                input.style().size.height,
                Some(px(PANEL_FILTER_INPUT_HEIGHT).into())
            );
            assert_eq!(input.style().flex_grow, Some(1.0));
            assert_eq!(input.style().padding.left, Some(px(8.0).into()));
            assert!(input.style().corner_radii.top_left.is_none());
        }
    }
}
