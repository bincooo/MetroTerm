//! Small status indicators. The application owns their visibility and meaning.
use crate::to_hsla;
use gpui::{ParentElement, SharedString, Styled, div, px, relative};
use metroterm_theme::{ColorRgba, UiTokens};

/// Maximum viewport width for workspace tabs, leaving room for status actions.
#[must_use]
pub fn create_status_workspace_width_limit(content_width: f32) -> f32 {
    if content_width.is_finite() {
        (content_width * 0.32).clamp(0.0, 400.0)
    } else {
        0.0
    }
}

/// Compact, square-cornered shortcut-prefix badge for the status bar.
pub fn create_status_shortcut_badge(label: impl Into<SharedString>, ui: &UiTokens) -> gpui::Div {
    let colors = crate::MetroDesignColors::from_ui(ui);
    div()
        .h(px(18.0))
        .px(px(5.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(to_hsla(colors.shortcut_bg))
        .text_color(to_hsla(colors.shortcut_text))
        .text_size(crate::ui_text_size(11.0))
        .font_weight(gpui::FontWeight::BOLD)
        .whitespace_nowrap()
        .child(label.into())
}

/// Horizontal percentage meter used by compact status panels.
pub fn create_meter(percent: f32, color: ColorRgba, ui: &UiTokens) -> gpui::Div {
    div()
        .w_full()
        .h(px(7.0))
        .flex_shrink_0()
        .bg(to_hsla(ui.mon_track))
        .child(
            div()
                .h_full()
                .w(relative((percent / 100.0).clamp(0.0, 1.0)))
                .bg(to_hsla(color)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use metroterm_theme::{MetroTheme, MetroThemeMode};
    fn luminance(color: metroterm_theme::ColorRgba) -> f64 {
        let channel = |c: u8| {
            let v = f64::from(c) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
    }

    #[test]
    fn workspace_strip_limit_is_bounded_for_narrow_and_large_windows() {
        assert_eq!(create_status_workspace_width_limit(0.0), 0.0);
        assert_eq!(create_status_workspace_width_limit(-1.0), 0.0);
        assert_eq!(create_status_workspace_width_limit(800.0), 256.0);
        assert_eq!(create_status_workspace_width_limit(2000.0), 400.0);
        assert_eq!(create_status_workspace_width_limit(f32::NAN), 0.0);
    }

    #[test]
    fn shortcut_badge_colors_are_legible_in_all_themes() {
        for mode in MetroThemeMode::ALL {
            let ui = MetroTheme::for_mode(mode).ui;
            let a = luminance(ui.status_prefix_bg);
            let b = luminance(ui.status_prefix_ink);
            assert!((a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5, "{mode:?}");
        }
    }

    #[test]
    fn monochrome_themes_use_neutral_shortcut_badge_colors() {
        for mode in [MetroThemeMode::Dark, MetroThemeMode::Light] {
            let ui = MetroTheme::for_mode(mode).ui;
            for c in [ui.status_prefix_bg, ui.status_prefix_ink] {
                assert_eq!((c.r, c.g), (c.g, c.b), "{mode:?}");
            }
        }
        let gold = MetroTheme::for_mode(MetroThemeMode::Gold).ui;
        assert_eq!(gold.status_prefix_bg.to_rgb_u32(), 0xd9b45a);
    }

    #[test]
    fn shortcut_badge_is_square_and_compact_in_all_themes() {
        for mode in MetroThemeMode::ALL {
            let ui = MetroTheme::for_mode(mode).ui;
            let mut badge = create_status_shortcut_badge("Ctrl+B", &ui);
            assert_eq!(badge.style().size.height, Some(px(18.0).into()));
            assert!(badge.style().corner_radii.top_left.is_none());
            assert_ne!(ui.status_prefix_bg, ui.status_prefix_ink);
        }
    }

    #[test]
    fn meter_accepts_out_of_range_percent() {
        let ui = MetroTheme::for_mode(MetroThemeMode::Dark).ui;
        for percent in [-10.0, 0.0, 50.0, 100.0, 150.0] {
            let _: gpui::Div = create_meter(percent, ui.mon_cpu, &ui);
        }
    }
}
