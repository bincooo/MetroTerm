//! Reusable square-cornered actions. Callers own business actions and enablement.
use crate::{IconName, create_icon, to_hsla, with_metro_tooltip};
use gpui::{
    AnyElement, App, ClickEvent, ElementId, Hsla, InteractiveElement, Interactivity, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, StyleRefinement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use metroterm_theme::{ColorRgba, UiTokens};

/// An icon-only button with themed hover, press feedback and a delayed tooltip.
#[allow(clippy::too_many_arguments)]
pub fn create_icon_button(
    id: impl Into<ElementId>,
    icon: IconName,
    icon_size: f32,
    w_px: f32,
    h_px: f32,
    fg: Hsla,
    hover_bg: Hsla,
    tip: impl Into<SharedString>,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    let active_bg = to_hsla(ui.active);
    with_metro_tooltip(
        div()
            .id(id)
            .w(px(w_px))
            .h(px(h_px))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .hover(move |s| s.bg(hover_bg))
            .active(move |s| s.bg(active_bg))
            .cursor_pointer()
            .child(create_icon(icon, icon_size, fg)),
        tip,
        ui,
    )
}

/// Standard call-to-action button; the caller supplies its action and label.
pub fn create_primary_button(id: impl Into<ElementId>, ui: &UiTokens) -> gpui::Stateful<gpui::Div> {
    let colors = crate::MetroDesignColors::from_ui(ui);
    let hover = colors.primary_hover;
    div()
        .id(id)
        .px(px(11.0))
        .h(px(24.0))
        .bg(to_hsla(colors.primary_bg))
        .hover(move |s| s.bg(to_hsla(hover)))
        .flex()
        .items_center()
        .justify_center()
        .text_size(crate::ui_text_size(11.5))
        .text_color(to_hsla(colors.primary_text))
        .cursor_pointer()
}

/// Shared secondary action for dialog footers.
pub fn create_secondary_button(
    id: impl Into<ElementId>,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    let hover = ui.control_hover;
    div()
        .id(id)
        .px(px(11.0))
        .h(px(24.0))
        .bg(to_hsla(ui.control_bg))
        .border_1()
        .border_color(to_hsla(ui.control_line))
        .hover(move |s| s.bg(to_hsla(hover)))
        .flex()
        .items_center()
        .justify_center()
        .text_size(crate::ui_text_size(11.5))
        .text_color(to_hsla(ui.ink))
        .cursor_pointer()
}

/// Native GPUI compact button retaining caller-owned events and Metro colors.
#[derive(gpui::IntoElement)]
pub struct MetroDialogButton {
    id: ElementId,
    button: gpui::Stateful<gpui::Div>,
    hover: Hsla,
    focus: Hsla,
}

impl Styled for MetroDialogButton {
    fn style(&mut self) -> &mut StyleRefinement {
        self.button.style()
    }
}

impl ParentElement for MetroDialogButton {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.button.extend(elements);
    }
}

impl InteractiveElement for MetroDialogButton {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.button.interactivity()
    }
}

impl MetroDialogButton {
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.button = self.button.on_click(handler);
        self
    }
}

impl RenderOnce for MetroDialogButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl gpui::IntoElement {
        // A keyed handle keeps Tab / Enter / Space activation and a11y focus
        // stable across re-renders, just like other native GPUI controls.
        let focus_handle = window
            .use_keyed_state(self.id, cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone()
            .tab_index(0)
            .tab_stop(true);
        let hover = self.hover;
        let focus = self.focus;
        self.button
            .role(gpui::accesskit::Role::Button)
            .track_focus(&focus_handle)
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(hover))
            .focus_visible(move |style| style.border_1().border_color(focus))
            .on_any_mouse_down(|_, window, _| window.prevent_default())
    }
}

fn dialog_button(
    id: impl Into<ElementId>,
    bg: Hsla,
    fg: Hsla,
    hover: Hsla,
    focus: Hsla,
) -> MetroDialogButton {
    let id = id.into();
    let button = div()
        .id(id.clone())
        .h(px(crate::METRO_COMPACT_FORM_HEIGHT))
        .px(px(14.0))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .whitespace_nowrap()
        .bg(bg)
        .text_size(crate::ui_text_size(11.5))
        .text_color(fg)
        .cursor_pointer();
    MetroDialogButton {
        id,
        button,
        hover,
        focus,
    }
}

/// Compact, preference-style native GPUI actions.
pub fn create_dialog_primary_button(id: impl Into<ElementId>, ui: &UiTokens) -> MetroDialogButton {
    let colors = crate::MetroDesignColors::from_ui(ui);
    dialog_button(
        id,
        to_hsla(colors.primary_bg),
        to_hsla(colors.primary_text),
        to_hsla(colors.primary_hover),
        to_hsla(colors.border_focus),
    )
    .border_0()
    .gap(px(7.0))
}

pub fn create_dialog_secondary_button(
    id: impl Into<ElementId>,
    ui: &UiTokens,
) -> MetroDialogButton {
    dialog_button(
        id,
        to_hsla(ui.control_bg),
        to_hsla(ui.ink),
        to_hsla(ui.control_hover),
        to_hsla(crate::MetroDesignColors::from_ui(ui).border_focus),
    )
    .border_1()
    .border_color(to_hsla(ui.control_line))
}

/// Destructive action; the caller still provides the confirmation and action.
pub fn create_dialog_danger_button(id: impl Into<ElementId>, ui: &UiTokens) -> MetroDialogButton {
    let colors = crate::MetroDesignColors::from_ui(ui);
    dialog_button(
        id,
        to_hsla(colors.danger_bg),
        to_hsla(colors.danger_text),
        to_hsla(colors.danger_hover),
        to_hsla(colors.border_focus),
    )
    .border_0()
}

/// Square close control: a light-theme hover uses a white mark on a red background.
/// Callers attach the close action; default styling remains neutral.
pub fn create_window_close_button(
    id: &'static str,
    width: f32,
    ui: &UiTokens,
    light_theme: bool,
) -> gpui::Stateful<gpui::Div> {
    let ink = to_hsla(ui.window_chrome_ink);
    let hover = to_hsla(ui.window_close_hover);
    div()
        .id(id)
        .group("metro-window-close")
        .w(px(width))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .hover(move |style| style.bg(hover))
        .cursor_pointer()
        .child(
            create_icon(IconName::Close, 14.0, ink).when(light_theme, |icon| {
                icon.group_hover("metro-window-close", |style| {
                    style.text_color(to_hsla(ColorRgba::rgb(0xffffff)))
                })
            }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use metroterm_theme::{MetroTheme, MetroThemeMode};

    fn luminance(c: ColorRgba) -> f64 {
        fn linear(v: u8) -> f64 {
            let s = f64::from(v) / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
    }
    fn contrast(a: ColorRgba, b: ColorRgba) -> f64 {
        let a = luminance(a);
        let b = luminance(b);
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn dialog_variants_follow_each_metro_theme() {
        for mode in MetroThemeMode::ALL {
            let ui = MetroTheme::for_mode(mode).ui;
            let colors = crate::MetroDesignColors::from_ui(&ui);
            let mut primary = create_dialog_primary_button("primary", &ui);
            assert_eq!(
                primary.style().background,
                Some(to_hsla(colors.primary_bg).into())
            );
            assert_eq!(
                primary.style().text.color,
                Some(to_hsla(colors.primary_text))
            );
            assert_eq!(primary.hover, to_hsla(colors.primary_hover));
            let mut secondary = create_dialog_secondary_button("secondary", &ui);
            assert_eq!(
                secondary.style().background,
                Some(to_hsla(ui.control_bg).into())
            );
            assert_eq!(secondary.style().text.color, Some(to_hsla(ui.ink)));
            assert_eq!(secondary.hover, to_hsla(ui.control_hover));
            let mut danger = create_dialog_danger_button("danger", &ui);
            assert_eq!(
                danger.style().background,
                Some(to_hsla(colors.danger_bg).into())
            );
            assert_eq!(danger.style().text.color, Some(to_hsla(colors.danger_text)));
            assert_eq!(danger.hover, to_hsla(colors.danger_hover));
        }
    }

    #[test]
    fn dialog_actions_are_compact_sharp_and_danger_text_is_readable() {
        for mode in MetroThemeMode::ALL {
            let ui = MetroTheme::for_mode(mode).ui;
            let mut danger = create_dialog_danger_button("danger", &ui);
            assert_eq!(danger.style().size.height, Some(px(26.0).into()));
            assert!(danger.style().corner_radii.top_left.is_none());
            assert!(contrast(ui.danger_button_bg, ColorRgba::rgb(0xffffff)) >= 4.5);
            assert!(contrast(ColorRgba::rgb(0x9f253b), ColorRgba::rgb(0xffffff)) >= 4.5);
            assert!(contrast(ui.ink, ui.menu_bg) >= 4.5);
            assert!(contrast(ui.muted, ui.menu_bg) >= 4.5);
        }
    }
}
