//! Delayed, theme-aware text and metadata tooltips.
use crate::to_hsla;
use gpui::{
    App, AppContext as _, BoxShadow, Context, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, TextRun, Window, div, point, prelude::FluentBuilder, px,
};
use metroterm_theme::UiTokens;
use std::{cell::RefCell, time::Duration};

const BUNDLED_TERMINAL_FONT_FAMILY: &str = "DejaVu Sans Mono";
/// Delay before showing an icon or metadata tooltip.
pub const METRO_TOOLTIP_DELAY: Duration = Duration::from_millis(1500);
/// Transparent margin for the compact tooltip and floating menu shadow.
pub const METRO_COMPACT_SHADOW_INSET: f32 = 6.0;

/// A compact theme-aware shadow for tooltips and detached menus.
#[must_use]
pub fn create_compact_popup_shadow(ui: &UiTokens) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: to_hsla(crate::MetroDesignColors::from_ui(ui).overlay_shadow),
        offset: point(px(0.0), px(1.0)),
        blur_radius: px(1.5),
        spread_radius: px(0.0),
        inset: false,
    }]
}
/// Theme-aware tooltip view for a short string or metadata rows.
pub struct MetroTooltip {
    text: SharedString,
    rows: Vec<(SharedString, SharedString)>,
    ui: UiTokens,
    dismissed: bool,
}
impl MetroTooltip {
    /// Build a tooltip with plain text and the supplied theme tokens.
    #[must_use]
    pub fn new(text: impl Into<SharedString>, ui: UiTokens) -> Self {
        Self {
            text: text.into(),
            rows: Vec::new(),
            ui,
            dismissed: false,
        }
    }
}
thread_local! {
    static LIVE_METRO_TOOLTIPS: RefCell<Vec<gpui::WeakEntity<MetroTooltip>>> = const { RefCell::new(Vec::new()) };
}
fn register_live_tooltip(entity: &gpui::Entity<MetroTooltip>) {
    LIVE_METRO_TOOLTIPS.with(|registry| {
        let mut registry = registry.borrow_mut();
        registry.retain(|weak| weak.upgrade().is_some());
        registry.push(entity.downgrade());
    });
}
/// Dismiss all currently registered tooltip views on this UI thread.
pub fn dismiss_metro_tooltips(cx: &mut App) {
    LIVE_METRO_TOOLTIPS.with(|registry| {
        let entries = std::mem::take(&mut *registry.borrow_mut());
        for weak in entries {
            let _ = weak.update(cx, |tip, cx| {
                tip.dismissed = true;
                cx.notify();
            });
        }
    });
}
impl Render for MetroTooltip {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(target_os = "windows")]
        let tooltip_font = if window
            .text_system()
            .all_font_names()
            .iter()
            .any(|n| n.eq_ignore_ascii_case("Microsoft YaHei"))
        {
            "Microsoft YaHei"
        } else {
            BUNDLED_TERMINAL_FONT_FAMILY
        };
        #[cfg(not(target_os = "windows"))]
        let tooltip_font = {
            let _ = window;
            BUNDLED_TERMINAL_FONT_FAMILY
        };
        let family = crate::resolve_ui_font_override(window).unwrap_or_else(|| tooltip_font.into());
        // Measure the actual labels with the same font and size as the tooltip.
        // A fixed width allows longer labels (or larger UI fonts) to overflow the border.
        let label_width = self
            .rows
            .iter()
            .map(|(label, _)| {
                let run = TextRun {
                    len: label.len(),
                    font: gpui::font(family.clone()),
                    color: to_hsla(self.ui.muted),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                f32::from(
                    window
                        .text_system()
                        .shape_line(label.clone(), crate::ui_text_size(12.0), &[run], None)
                        .width(),
                )
            })
            .fold(75.0_f32, f32::max)
            .ceil();
        div().when(!self.dismissed, |root| {
            root.p(px(METRO_COMPACT_SHADOW_INSET)).child(
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .bg(to_hsla(self.ui.menu_bg))
                    .border_1()
                    .border_color(to_hsla(self.ui.menu_line))
                    .shadow(create_compact_popup_shadow(&self.ui))
                    .font_family(family)
                    .text_size(crate::ui_text_size(12.0))
                    .text_color(to_hsla(self.ui.ink))
                    .whitespace_nowrap()
                    .when(self.rows.is_empty(), |el| el.child(self.text.clone()))
                    .when(!self.rows.is_empty(), |el| {
                        el.flex()
                            .flex_col()
                            .gap(px(3.0))
                            .children(self.rows.iter().map(|(label, value)| {
                                div()
                                    .flex()
                                    .items_start()
                                    .gap(px(16.0))
                                    .child(
                                        div()
                                            .w(px(label_width))
                                            .flex_shrink_0()
                                            .text_right()
                                            .text_color(to_hsla(self.ui.muted))
                                            .child(label.clone()),
                                    )
                                    .child(
                                        div().text_color(to_hsla(self.ui.ink)).child(value.clone()),
                                    )
                            }))
                    }),
            )
        })
    }
}
/// Attach a delayed plain-text tooltip and dismiss it on pointer press.
pub fn with_metro_tooltip<E: StatefulInteractiveElement>(
    el: E,
    tip: impl Into<SharedString>,
    ui: &UiTokens,
) -> E {
    let tip = tip.into();
    let ui_tokens = *ui;
    el.capture_any_mouse_down(|_, _, cx| dismiss_metro_tooltips(cx))
        .tooltip(move |_window, cx| {
            let entity = cx.new(|_| MetroTooltip::new(tip.clone(), ui_tokens));
            register_live_tooltip(&entity);
            entity.into()
        })
        .tooltip_show_delay(METRO_TOOLTIP_DELAY)
}
/// A structured, two-column tooltip for metadata rows.
pub fn with_metro_table_tooltip<E: StatefulInteractiveElement>(
    el: E,
    rows: Vec<(String, String)>,
    ui: &UiTokens,
) -> E {
    let rows: Vec<(SharedString, SharedString)> = rows
        .into_iter()
        .map(|(label, value)| (label.into(), value.replace(['\t', '\n', '\r'], " ").into()))
        .collect();
    let ui_tokens = *ui;
    el.capture_any_mouse_down(|_, _, cx| dismiss_metro_tooltips(cx))
        .tooltip(move |_window, cx| {
            let rows = rows.clone();
            let entity = cx.new(|_| MetroTooltip {
                text: "".into(),
                rows,
                ui: ui_tokens,
                dismissed: false,
            });
            register_live_tooltip(&entity);
            entity.into()
        })
        .tooltip_show_delay(METRO_TOOLTIP_DELAY)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tooltip_stays_close_and_its_shadow_fits_all_sides() {
        use metroterm_theme::{MetroTheme, MetroThemeMode};
        assert_eq!(METRO_COMPACT_SHADOW_INSET, 6.0);
        for mode in MetroThemeMode::ALL {
            let ui = MetroTheme::for_mode(mode).ui;
            let shadows = create_compact_popup_shadow(&ui);
            let shadow = &shadows[0];
            assert!(shadow.blur_radius * 3.0 + shadow.offset.y <= px(METRO_COMPACT_SHADOW_INSET));
            assert!(shadow.color.a > 0.0);
            assert!(!shadow.inset);
        }
    }

    #[test]
    fn tooltip_delay_remains_compact_and_predictable() {
        assert_eq!(METRO_TOOLTIP_DELAY, Duration::from_millis(1500));
    }
}
