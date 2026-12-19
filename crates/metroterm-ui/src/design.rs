//! Shared semantic design variables for Metro components.
//!
//! `metroterm-theme` remains the single source of palette values; this module
//! names the visual roles used by reusable UI without owning application state.
use metroterm_theme::{ColorRgba, MetroTheme, MetroThemeMode, UiTokens};

/// Theme-resolved semantic colors. Identical names are used in all three modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MetroDesignColors {
    pub surface_base: ColorRgba,
    pub surface_panel: ColorRgba,
    pub surface_control: ColorRgba,
    pub surface_overlay: ColorRgba,
    pub surface_chrome: ColorRgba,
    pub surface_status: ColorRgba,
    pub surface_terminal: ColorRgba,
    pub text_primary: ColorRgba,
    pub text_secondary: ColorRgba,
    pub text_faint: ColorRgba,
    pub text_control: ColorRgba,
    pub text_placeholder: ColorRgba,
    pub border_default: ColorRgba,
    pub border_subtle: ColorRgba,
    pub border_control: ColorRgba,
    pub border_focus: ColorRgba,
    pub border_overlay: ColorRgba,
    pub border_window: ColorRgba,
    pub interaction_hover: ColorRgba,
    pub interaction_pressed: ColorRgba,
    pub control_hover: ColorRgba,
    pub overlay_hover: ColorRgba,
    pub overlay_shadow: ColorRgba,
    pub primary_bg: ColorRgba,
    pub primary_text: ColorRgba,
    pub primary_hover: ColorRgba,
    pub danger_bg: ColorRgba,
    pub danger_text: ColorRgba,
    pub danger_hover: ColorRgba,
    pub shortcut_bg: ColorRgba,
    pub shortcut_text: ColorRgba,
}

impl MetroDesignColors {
    /// Resolve semantic roles from an existing palette, including caller overrides.
    #[must_use]
    pub const fn from_ui(ui: &UiTokens) -> Self {
        Self {
            surface_base: ui.bg,
            surface_panel: ui.panel,
            surface_control: ui.control_bg,
            surface_overlay: ui.menu_bg,
            surface_chrome: ui.pane_title_bg,
            surface_status: ui.status_bar_bg,
            surface_terminal: ui.terminal,
            text_primary: ui.ink,
            text_secondary: ui.muted,
            text_faint: ui.faint,
            text_control: ui.control_text,
            text_placeholder: ui.placeholder,
            border_default: ui.line,
            border_subtle: ui.line_soft,
            border_control: ui.control_line,
            border_focus: ui.control_focus,
            border_overlay: ui.menu_line,
            border_window: ui.window_border,
            interaction_hover: ui.hover,
            interaction_pressed: ui.active,
            control_hover: ui.control_hover,
            overlay_hover: ui.menu_hover,
            overlay_shadow: ui.menu_shadow,
            primary_bg: ui.primary_button_bg,
            primary_text: ui.primary_button_ink,
            primary_hover: ui.primary_button_hover_bg,
            danger_bg: ui.danger_button_bg,
            // Danger confirmation uses white in all modes; UiTokens::danger_button_ink
            // has other uses and is intentionally black in Light.
            danger_text: ColorRgba::rgb(0xffffff),
            danger_hover: ColorRgba::rgb(0x9f253b),
            shortcut_bg: ui.status_prefix_bg,
            shortcut_text: ui.status_prefix_ink,
        }
    }
}


/// Segmented single-choice track height in logical pixels.
pub const METRO_SEGMENTED_HEIGHT: f32 = 28.0;
/// Standard title and fixed footer heights in logical pixels.
pub const METRO_DIALOG_TITLE_HEIGHT: f32 = 30.0;
pub const METRO_DIALOG_FOOTER_HEIGHT: f32 = 44.0;
/// Horizontal padding in dialog content and footer.
pub const METRO_DIALOG_HORIZONTAL_INSET: f32 = 20.0;


/// Reusable UI design variables, resolved from a theme or an existing palette.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MetroDesignTokens {
    pub colors: MetroDesignColors,
    pub metrics: MetroDesignMetrics,
}

impl MetroDesignTokens {
    #[must_use]
    pub fn for_mode(mode: MetroThemeMode) -> Self {
        Self::from_ui(&MetroTheme::for_mode(mode).ui)
    }

    #[must_use]
    pub fn from_ui(ui: &UiTokens) -> Self {
        Self {
            colors: MetroDesignColors::from_ui(ui),
            metrics: MetroDesignMetrics::default(),
        }
    }
}

/// Theme-independent, logical-pixel geometry for the shared component system.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MetroDesignMetrics {
    pub corner_radius: f32,
    pub space_tight: f32,
    pub space_related: f32,
    pub space_group: f32,
    pub compact_control_height: f32,
    pub segmented_height: f32,
    pub menu_row_height: f32,
    pub select_gap: f32,
    pub compact_shadow_inset: f32,
    pub dialog_title_height: f32,
    pub dialog_footer_height: f32,
    pub dialog_horizontal_inset: f32,
}

impl Default for MetroDesignMetrics {
    fn default() -> Self {
        Self {
            corner_radius: 0.0,
            space_tight: crate::METRO_SPACE_TIGHT,
            space_related: crate::METRO_SPACE_RELATED,
            space_group: crate::METRO_SPACE_GROUP,
            compact_control_height: crate::METRO_COMPACT_FORM_HEIGHT,
            segmented_height: METRO_SEGMENTED_HEIGHT,
            menu_row_height: crate::METRO_MENU_ROW_HEIGHT,
            select_gap: crate::METRO_SELECT_GAP,
            compact_shadow_inset: crate::METRO_COMPACT_SHADOW_INSET,
            dialog_title_height: METRO_DIALOG_TITLE_HEIGHT,
            dialog_footer_height: METRO_DIALOG_FOOTER_HEIGHT,
            dialog_horizontal_inset: METRO_DIALOG_HORIZONTAL_INSET,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_roles_resolve_from_each_theme_without_a_second_palette() {
        for mode in MetroThemeMode::ALL {
            let theme = MetroTheme::for_mode(mode);
            let design = MetroDesignTokens::for_mode(mode);
            assert_eq!(design, MetroDesignTokens::from_ui(&theme.ui));
            assert_eq!(design.colors.surface_control, theme.ui.control_bg);
            assert_eq!(design.colors.surface_overlay, theme.ui.menu_bg);
            assert_eq!(design.colors.text_placeholder, theme.ui.placeholder);
            assert_eq!(design.colors.border_focus, theme.ui.control_focus);
            assert_eq!(design.colors.overlay_shadow, theme.ui.menu_shadow);
            assert_eq!(design.colors.shortcut_bg, theme.ui.status_prefix_bg);
            assert_eq!(design.metrics.corner_radius, 0.0);
        }
        let dark = MetroDesignTokens::for_mode(MetroThemeMode::Dark);
        let light = MetroDesignTokens::for_mode(MetroThemeMode::Light);
        let gold = MetroDesignTokens::for_mode(MetroThemeMode::Gold);
        assert_ne!(dark.colors.surface_overlay, light.colors.surface_overlay);
        assert_ne!(dark.colors.primary_bg, gold.colors.primary_bg);
        assert_eq!(dark.metrics, light.metrics);
        assert_eq!(light.metrics, gold.metrics);
    }

    #[test]
    fn existing_palette_overrides_are_respected() {
        let mut ui = UiTokens::light();
        ui.control_bg = ColorRgba::rgb(0x123456);
        assert_eq!(
            MetroDesignTokens::from_ui(&ui).colors.surface_control,
            ui.control_bg
        );
    }
}
