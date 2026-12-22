//! MetroTerm sharp Metro design tokens, 3-theme palette system (`Dark`, `Light`, `Gold`),
//! 16/256-color Monokai ANSI terminal schemes, and layout metrics.
//!
//! Reference:
//! - UI & Palette: `bincooo/MetroTerm` (`src/styles/colors.css`, `src/lib/terminal/scheme.ts`)
//! - Token architecture: `AnalyseDeCircuit/oxideterm` (`crates/oxideterm-theme`)

pub mod itermcolors;
mod terminal_highlight;
pub use terminal_highlight::KeywordKind;

use serde::{Deserialize, Serialize};

/// Compact 8-bit RGBA color value convertible to both GPUI (`rgb`/`rgba`) and `alacritty_terminal` (`RgbColor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ColorRgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl ColorRgba {
    #[must_use]
    pub const fn rgb(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as u8,
            g: ((hex >> 8) & 0xFF) as u8,
            b: (hex & 0xFF) as u8,
            a: 0xFF,
        }
    }

    #[must_use]
    pub const fn rgba(hex: u32) -> Self {
        Self {
            r: ((hex >> 24) & 0xFF) as u8,
            g: ((hex >> 16) & 0xFF) as u8,
            b: ((hex >> 8) & 0xFF) as u8,
            a: (hex & 0xFF) as u8,
        }
    }

    #[must_use]
    pub const fn with_alpha(self, alpha: u8) -> Self {
        Self { a: alpha, ..self }
    }

    /// Packed `0xRRGGBB` integer expected by `gpui::rgb`.
    #[must_use]
    pub const fn to_rgb_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    /// Packed `0xRRGGBBAA` integer expected by `gpui::rgba`.
    #[must_use]
    pub const fn to_rgba_u32(self) -> u32 {
        ((self.r as u32) << 24) | ((self.g as u32) << 16) | ((self.b as u32) << 8) | (self.a as u32)
    }

    /// CSS hex string (`#rrggbb` or `#rrggbbaa`) for SVG / config export.
    #[must_use]
    pub fn to_css_hex(self) -> String {
        if self.a == 0xFF {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        } else {
            format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, self.a)
        }
    }
}

/// MetroTerm built-in theme modes (`theme-dark`, `theme-light`, `theme-gold`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MetroThemeMode {
    #[default]
    Dark,
    Light,
    Gold,
}

impl MetroThemeMode {
    pub const ALL: [Self; 3] = [Self::Dark, Self::Light, Self::Gold];

    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Gold,
            Self::Gold => Self::Dark,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::Gold => "Gold",
        }
    }

    #[must_use]
    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Dark | Self::Gold)
    }
}

/// Sharp-corner Metro geometry & workbench layout dimensions.
///
/// Enforces MetroTerm's 0px border-radius rule (`Z = 0` flat-at-rest surfaces) and the exact
/// 4-zone workbench specification:
/// - Left Panel: `340px` default, full height above status bar
/// - Right Panel: `280px` default, upper-right beside terminal panel
/// - Footer Panel (Sender): `152px` default (min `90px`), spanning middle + right columns
/// - Status Bar: `26px` height, full window width
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MetroMetrics {
    pub corner_radius: f32,
    pub window_chrome_height: f32,
    pub menu_bar_height: f32,
    pub pane_title_height: f32,
    pub tab_bar_height: f32,
    pub terminal_toolbar_height: f32,
    pub status_bar_height: f32,
    pub ui_row_height: f32,
    pub header_input_height: f32,
    pub left_panel_default_width: f32,
    pub right_panel_default_width: f32,
    pub footer_sender_default_height: f32,
    pub panel_min_width: f32,
    pub sender_min_height: f32,
    pub splitter_hairline: f32,
    pub splitter_hit_slop: f32,
    pub terminal_font_size: f32,
    pub terminal_line_height_ratio: f32,
    pub ui_font_size: f32,
    pub ui_font_small: f32,
    pub gutter_width: f32,
}

impl Default for MetroMetrics {
    fn default() -> Self {
        Self {
            corner_radius: 0.0,
            window_chrome_height: 30.0,
            menu_bar_height: 26.0,
            pane_title_height: 27.0,
            tab_bar_height: 27.0,
            terminal_toolbar_height: 39.0,
            status_bar_height: 26.0,
            ui_row_height: 25.0,
            header_input_height: 28.0,
            left_panel_default_width: 340.0,
            right_panel_default_width: 280.0,
            footer_sender_default_height: 152.0,
            panel_min_width: 180.0,
            sender_min_height: 90.0,
            splitter_hairline: 4.0,
            splitter_hit_slop: 6.0,
            terminal_font_size: 13.0,
            terminal_line_height_ratio: 1.42,
            ui_font_size: 13.0,
            ui_font_small: 12.0,
            gutter_width: 48.0,
        }
    }
}

/// Complete semantic & component UI tokens from `MetroTerm/src/styles/colors.css`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiTokens {
    // Surfaces & text
    pub page_bg: ColorRgba,
    pub page_ink: ColorRgba,
    pub bg: ColorRgba,
    pub chrome: ColorRgba,
    pub chrome_2: ColorRgba,
    pub panel: ColorRgba,
    pub panel_2: ColorRgba,
    pub terminal: ColorRgba,
    pub xterm_bg: ColorRgba,
    pub line: ColorRgba,
    pub line_soft: ColorRgba,
    pub ink: ColorRgba,
    pub ink_active: ColorRgba,
    pub agent_ink: ColorRgba,
    pub strong_ink: ColorRgba,
    pub muted: ColorRgba,
    pub faint: ColorRgba,
    pub hover: ColorRgba,
    pub active: ColorRgba,
    pub violet: ColorRgba,

    // Form controls & buttons
    pub control_bg: ColorRgba,
    pub control_hover: ColorRgba,
    pub control_line: ColorRgba,
    pub control_focus: ColorRgba,
    pub control_text: ColorRgba,
    /// Segmented control track, outline, selected surface and label.
    pub segmented_track: ColorRgba,
    pub segmented_line: ColorRgba,
    pub segmented_selected: ColorRgba,
    pub segmented_selected_line: ColorRgba,
    pub segmented_selected_ink: ColorRgba,
    /// Placeholder text only; actual input retains its normal foreground.
    pub placeholder: ColorRgba,
    pub caret: ColorRgba,
    pub checkbox_mark: ColorRgba,
    pub checkbox_checked_line: ColorRgba,
    pub radio_dot: ColorRgba,
    pub stepper_disabled: ColorRgba,
    pub stepper_normal: ColorRgba,
    pub stepper_focus: ColorRgba,
    pub stepper_hover: ColorRgba,
    pub stepper_hover_bg: ColorRgba,
    pub filter_bg: ColorRgba,
    pub filter_line: ColorRgba,
    pub focus_ring: ColorRgba,
    pub primary_button_bg: ColorRgba,
    pub primary_button_ink: ColorRgba,
    pub primary_button_hover_bg: ColorRgba,
    pub danger_button_bg: ColorRgba,
    pub danger_button_ink: ColorRgba,

    // Dialog titlebar colors, including the category badge.
    pub dialog_title_bg: ColorRgba,
    pub dialog_title_ink: ColorRgba,
    pub dialog_category_bg: ColorRgba,
    pub dialog_category_ink: ColorRgba,

    // Window frame, menu bar & status bar
    pub window_border: ColorRgba,
    pub window_chrome_line: ColorRgba,
    pub window_chrome_ink: ColorRgba,
    pub window_name_ink: ColorRgba,
    pub window_close_hover: ColorRgba,
    pub menu_bar_bg: ColorRgba,
    pub menu_bar_line: ColorRgba,
    /// Optional static top-to-bottom menu bar fill `Some((top, bottom))`.
    /// Only the Gold theme sets it; `None` keeps the solid `menu_bar_bg`.
    pub menu_bar_gradient: Option<(ColorRgba, ColorRgba)>,
    pub menu_item_ink: ColorRgba,
    pub status_bar_bg: ColorRgba,
    pub status_bar_line: ColorRgba,
    pub status_bar_ink: ColorRgba,
    pub status_theme_ink: ColorRgba,
    pub status_prefix_bg: ColorRgba,
    pub status_prefix_ink: ColorRgba,
    pub split_handle_bg: ColorRgba,
    pub split_handle_hover_bg: ColorRgba,

    // Panels, tabs, toolbar & gutter
    pub pane_title_bg: ColorRgba,
    pub pane_title_ink: ColorRgba,
    pub tab_bar_bg: ColorRgba,
    pub session_tab_ink: ColorRgba,
    pub session_tab_hover_bg: ColorRgba,
    pub session_tab_active_bg: ColorRgba,
    pub session_tab_top_accent: Option<ColorRgba>,
    pub icon_terminal_tab: ColorRgba,
    pub icon_session: ColorRgba,
    pub terminal_toolbar_bg: ColorRgba,
    pub terminal_breadcrumb_bg: ColorRgba,
    pub terminal_breadcrumb_line: ColorRgba,
    pub terminal_breadcrumb_ink: ColorRgba,
    pub gutter_ink: ColorRgba,
    pub gutter_time_ink: ColorRgba,
    pub gutter_current: ColorRgba,
    pub gutter_picked: ColorRgba,
    pub terminal_line_highlight: ColorRgba,
    pub find_current_bg: ColorRgba,
    pub find_other_bg: ColorRgba,
    pub tmux_line: ColorRgba,
    pub tmux_focus_line: ColorRgba,

    // Status & accents
    pub accent_online: ColorRgba,
    pub status_online_glow: ColorRgba,
    pub status_connecting: ColorRgba,
    /// Text/icon color for an agent waiting for input.
    pub agent_blocked_ink: ColorRgba,
    pub status_dot_offline: ColorRgba,
    pub error_dot: ColorRgba,
    pub link: ColorRgba,
    pub tunnel_running: ColorRgba,

    // Explorer & Filer
    pub session_quickbar_bg: ColorRgba,
    pub row_ink: ColorRgba,
    pub group_row_ink: ColorRgba,
    pub group_row_hover_bg: ColorRgba,
    pub tree_row_active_bg: ColorRgba,
    pub tree_row_active_ink: ColorRgba,
    pub filer_head_ink: ColorRgba,
    pub filer_icon_ink: ColorRgba,
    pub filer_selected_bg: ColorRgba,

    // Monitor charts
    pub mon_cpu: ColorRgba,
    pub mon_mem: ColorRgba,
    pub mon_rx: ColorRgba,
    pub mon_tx: ColorRgba,
    pub mon_hot: ColorRgba,
    pub mon_track: ColorRgba,

    // Footer Sender
    pub sender_play: ColorRgba,
    pub sender_stop: ColorRgba,
    pub sender_controls_ink: ColorRgba,
    pub sender_field_bg: ColorRgba,
    pub sender_field_line: ColorRgba,
    pub sender_bg: ColorRgba,
    pub sender_text_bg: ColorRgba,

    // Overlays, Menus & Scrollbars
    pub menu_bg: ColorRgba,
    pub menu_line: ColorRgba,
    pub menu_hover: ColorRgba,
    pub menu_shadow: ColorRgba,
    pub menu_check: ColorRgba,
    pub backdrop: ColorRgba,
    pub sb_thumb: ColorRgba,
    pub sb_thumb_hover: ColorRgba,
    pub sb_thumb_active: ColorRgba,
}

impl UiTokens {
    #[must_use]
    pub const fn dark() -> Self {
        Self {
            page_bg: ColorRgba::rgb(0x171717),
            page_ink: ColorRgba::rgb(0xdbdbdb),
            bg: ColorRgba::rgb(0x191919),
            chrome: ColorRgba::rgb(0x292929),
            chrome_2: ColorRgba::rgb(0x202020),
            panel: ColorRgba::rgb(0x1d1d1d),
            panel_2: ColorRgba::rgb(0x171717),
            terminal: ColorRgba::rgb(0x171717),
            xterm_bg: ColorRgba::rgb(0x171717),
            line: ColorRgba::rgb(0x3a3a3a),
            line_soft: ColorRgba::rgb(0x2a2a2a),
            ink: ColorRgba::rgb(0xdedede),
            ink_active: ColorRgba::rgb(0xdedede),
            agent_ink: ColorRgba::rgb(0xdedede),
            strong_ink: ColorRgba::rgb(0xb8b8b8),
            muted: ColorRgba::rgb(0x898989),
            faint: ColorRgba::rgb(0x5a5a5a),
            hover: ColorRgba::rgb(0x262626),
            active: ColorRgba::rgb(0x333333),
            violet: ColorRgba::rgb(0x8a8a8a),

            control_bg: ColorRgba::rgb(0x1b1b1b),
            control_hover: ColorRgba::rgb(0x222222),
            control_line: ColorRgba::rgb(0x383838),
            control_focus: ColorRgba::rgb(0x626262),
            control_text: ColorRgba::rgb(0xbcbcbc),
            segmented_track: ColorRgba::rgb(0x1b1b1b),
            segmented_line: ColorRgba::rgb(0x383838),
            segmented_selected: ColorRgba::rgb(0x393939),
            segmented_selected_line: ColorRgba::rgb(0x535353),
            segmented_selected_ink: ColorRgba::rgb(0xdedede),
            placeholder: ColorRgba::rgb(0x808080),
            caret: ColorRgba::rgb(0xdedede),
            checkbox_mark: ColorRgba::rgb(0xe8e8e8),
            checkbox_checked_line: ColorRgba::rgb(0x6e6e6e),
            radio_dot: ColorRgba::rgb(0xe8e8e8),
            stepper_disabled: ColorRgba::rgb(0x4a4a4a),
            stepper_normal: ColorRgba::rgb(0xb0b0b0),
            stepper_focus: ColorRgba::rgb(0xeeeeee),
            stepper_hover: ColorRgba::rgb(0xffffff),
            stepper_hover_bg: ColorRgba::rgb(0x303238),
            filter_bg: ColorRgba::rgb(0x1b1b1b),
            filter_line: ColorRgba::rgb(0x383838),
            focus_ring: ColorRgba::rgb(0xc7c7c7),
            primary_button_bg: ColorRgba::rgb(0xc9c9c9),
            primary_button_ink: ColorRgba::rgb(0x111111),
            primary_button_hover_bg: ColorRgba::rgb(0xeeeeee),
            danger_button_bg: ColorRgba::rgb(0xc4314b),
            danger_button_ink: ColorRgba::rgb(0xffffff),

            dialog_title_bg: ColorRgba::rgb(0x292929),
            dialog_title_ink: ColorRgba::rgb(0xdedede),
            dialog_category_bg: ColorRgba::rgb(0xd0d0d0),
            dialog_category_ink: ColorRgba::rgb(0x111111),

            window_border: ColorRgba::rgb(0x464646),
            window_chrome_line: ColorRgba::rgb(0x111111),
            window_chrome_ink: ColorRgba::rgb(0xc2c2c2),
            window_name_ink: ColorRgba::rgb(0xd3d3d3),
            window_close_hover: ColorRgba::rgb(0xc42b1c),
            menu_bar_bg: ColorRgba::rgb(0x202020),
            menu_bar_line: ColorRgba::rgb(0x3a3a3a),
            menu_bar_gradient: None,
            menu_item_ink: ColorRgba::rgb(0xb9b9b9),
            status_bar_bg: ColorRgba::rgb(0x232323),
            status_bar_line: ColorRgba::rgb(0x111111),
            status_bar_ink: ColorRgba::rgb(0xa0a0a0),
            status_theme_ink: ColorRgba::rgb(0x898989),
            status_prefix_bg: ColorRgba::rgb(0xbdbdbd),
            status_prefix_ink: ColorRgba::rgb(0x111111),
            split_handle_bg: ColorRgba::rgb(0x2a2a2a),
            split_handle_hover_bg: ColorRgba::rgb(0x8a8a8a),

            pane_title_bg: ColorRgba::rgb(0x202020),
            pane_title_ink: ColorRgba::rgb(0xa7a7a7),
            tab_bar_bg: ColorRgba::rgb(0x1a1a1a),
            session_tab_ink: ColorRgba::rgb(0x989898),
            session_tab_hover_bg: ColorRgba::rgb(0x1d1d1d),
            session_tab_active_bg: ColorRgba::rgb(0x333333),
            session_tab_top_accent: None,
            icon_terminal_tab: ColorRgba::rgb(0xe27e39),
            icon_session: ColorRgba::rgb(0xdb904d),
            terminal_toolbar_bg: ColorRgba::rgb(0x202020),
            terminal_breadcrumb_bg: ColorRgba::rgb(0x1a1a1a),
            terminal_breadcrumb_line: ColorRgba::rgb(0x333333),
            terminal_breadcrumb_ink: ColorRgba::rgb(0x939393),
            gutter_ink: ColorRgba::rgb(0x5a5a5a),
            gutter_time_ink: ColorRgba::rgb(0x747474),
            gutter_current: ColorRgba::rgb(0xe06666),
            gutter_picked: ColorRgba::rgb(0xf2f2f2),
            terminal_line_highlight: ColorRgba::rgba(0xffffff14),
            find_current_bg: ColorRgba::rgb(0x23718a),
            find_other_bg: ColorRgba::rgb(0x1f3f4b),
            tmux_line: ColorRgba::rgb(0x3a3a3a),
            tmux_focus_line: ColorRgba::rgb(0xc9d25e),

            accent_online: ColorRgba::rgb(0xc9d25e),
            status_online_glow: ColorRgba::rgba(0xc9d22b22),
            status_connecting: ColorRgba::rgb(0xe3a853),
            agent_blocked_ink: ColorRgba::rgb(0xe06666),
            status_dot_offline: ColorRgba::rgb(0x696969),
            error_dot: ColorRgba::rgb(0xd9534f),
            link: ColorRgba::rgb(0x8dcaff),
            tunnel_running: ColorRgba::rgb(0x5fae6e),

            session_quickbar_bg: ColorRgba::rgb(0x1b1b1b),
            row_ink: ColorRgba::rgb(0xb9b9b9),
            group_row_ink: ColorRgba::rgb(0xa6a6a6),
            group_row_hover_bg: ColorRgba::rgb(0x282828),
            tree_row_active_bg: ColorRgba::rgb(0x303030),
            tree_row_active_ink: ColorRgba::rgb(0xededed),
            filer_head_ink: ColorRgba::rgb(0x898989),
            filer_icon_ink: ColorRgba::rgb(0x8a8a8a),
            filer_selected_bg: ColorRgba::rgb(0x333333),

            mon_cpu: ColorRgba::rgb(0x6f9a7c),
            mon_mem: ColorRgba::rgb(0x6a8fb0),
            mon_rx: ColorRgba::rgb(0x6a8fb0),
            mon_tx: ColorRgba::rgb(0xb88a5c),
            mon_hot: ColorRgba::rgb(0xc45c55),
            mon_track: ColorRgba::rgb(0x262626),

            sender_play: ColorRgba::rgb(0x73b26f),
            sender_stop: ColorRgba::rgb(0xd06a5f),
            sender_controls_ink: ColorRgba::rgb(0x9a9a9a),
            sender_field_bg: ColorRgba::rgb(0x1b1b1b),
            sender_field_line: ColorRgba::rgb(0x383838),
            sender_bg: ColorRgba::rgb(0x1a1a1a),
            sender_text_bg: ColorRgba::rgb(0x1b1b1b),

            menu_bg: ColorRgba::rgb(0x1e1e1e),
            menu_line: ColorRgba::rgb(0x3a3a3a),
            menu_hover: ColorRgba::rgb(0x2c2c2c),
            menu_shadow: ColorRgba::rgba(0x00000099),
            menu_check: ColorRgba::rgb(0xdedede),
            backdrop: ColorRgba::rgba(0x000000aa),
            sb_thumb: ColorRgba::rgba(0xffffff33),
            sb_thumb_hover: ColorRgba::rgba(0xffffff6b),
            sb_thumb_active: ColorRgba::rgba(0xffffff8c),
        }
    }

    #[must_use]
    pub const fn light() -> Self {
        Self {
            page_bg: ColorRgba::rgb(0xececea),
            page_ink: ColorRgba::rgb(0x1e1e1e),
            bg: ColorRgba::rgb(0xf3f3f3),
            chrome: ColorRgba::rgb(0xe8e8e8),
            chrome_2: ColorRgba::rgb(0xeeeeee),
            panel: ColorRgba::rgb(0xfafafa),
            panel_2: ColorRgba::rgb(0xf0f0f0),
            terminal: ColorRgba::rgb(0xfafafa),
            xterm_bg: ColorRgba::rgb(0xfafafa),
            line: ColorRgba::rgb(0xcfcfcf),
            line_soft: ColorRgba::rgb(0xe1e1e1),
            ink: ColorRgba::rgb(0x1e1e1e),
            ink_active: ColorRgba::rgb(0x1e1e1e),
            agent_ink: ColorRgba::rgb(0x2e69ff),
            strong_ink: ColorRgba::rgb(0x1e1e1e),
            muted: ColorRgba::rgb(0x5c5c5c),
            faint: ColorRgba::rgb(0x8e8e8e),
            hover: ColorRgba::rgb(0xececec),
            active: ColorRgba::rgb(0xe3e3e3),
            violet: ColorRgba::rgb(0x9a9a9a),

            control_bg: ColorRgba::rgb(0xffffff),
            control_hover: ColorRgba::rgb(0xf6f6f6),
            control_line: ColorRgba::rgb(0xc9c9c9),
            control_focus: ColorRgba::rgb(0x707070),
            control_text: ColorRgba::rgb(0x1e1e1e),
            segmented_track: ColorRgba::rgb(0xf0f0f0),
            segmented_line: ColorRgba::rgb(0xcfcfcf),
            segmented_selected: ColorRgba::rgb(0xffffff),
            segmented_selected_line: ColorRgba::rgb(0xd9d9d9),
            segmented_selected_ink: ColorRgba::rgb(0x1e1e1e),
            placeholder: ColorRgba::rgb(0x909090),
            caret: ColorRgba::rgb(0x333333),
            checkbox_mark: ColorRgba::rgb(0x555555),
            checkbox_checked_line: ColorRgba::rgb(0x707070),
            radio_dot: ColorRgba::rgb(0x555555),
            stepper_disabled: ColorRgba::rgb(0xb5b5b5),
            stepper_normal: ColorRgba::rgb(0x5c5c5c),
            stepper_focus: ColorRgba::rgb(0x333333),
            stepper_hover: ColorRgba::rgb(0x1e1e1e),
            stepper_hover_bg: ColorRgba::rgb(0xefefef),
            filter_bg: ColorRgba::rgb(0xffffff),
            filter_line: ColorRgba::rgb(0xc9c9c9),
            focus_ring: ColorRgba::rgb(0x383838),
            primary_button_bg: ColorRgba::rgb(0x363636),
            primary_button_ink: ColorRgba::rgb(0xeeeeee),
            primary_button_hover_bg: ColorRgba::rgb(0x111111),
            danger_button_bg: ColorRgba::rgb(0xc4314b),
            danger_button_ink: ColorRgba::rgb(0x000000),

            dialog_title_bg: ColorRgba::rgb(0xf0f0f0),
            dialog_title_ink: ColorRgba::rgb(0x1e1e1e),
            dialog_category_bg: ColorRgba::rgb(0x3a3a3a),
            dialog_category_ink: ColorRgba::rgb(0xffffff),

            window_border: ColorRgba::rgb(0x8c8c8c),
            window_chrome_line: ColorRgba::rgb(0xcfcfcf),
            window_chrome_ink: ColorRgba::rgb(0x5c5c5c),
            window_name_ink: ColorRgba::rgb(0x1e1e1e),
            window_close_hover: ColorRgba::rgb(0xc42b1c),
            menu_bar_bg: ColorRgba::rgb(0xeeeeee),
            menu_bar_line: ColorRgba::rgb(0xe1e1e1),
            menu_bar_gradient: None,
            menu_item_ink: ColorRgba::rgb(0x333333),
            status_bar_bg: ColorRgba::rgb(0xe8e8e8),
            status_bar_line: ColorRgba::rgb(0xcfcfcf),
            status_bar_ink: ColorRgba::rgb(0x5c5c5c),
            status_theme_ink: ColorRgba::rgb(0x5c5c5c),
            status_prefix_bg: ColorRgba::rgb(0x333333),
            status_prefix_ink: ColorRgba::rgb(0xffffff),
            split_handle_bg: ColorRgba::rgb(0xe1e1e1),
            split_handle_hover_bg: ColorRgba::rgb(0xb8b8b8),

            pane_title_bg: ColorRgba::rgb(0xf0f0f0),
            pane_title_ink: ColorRgba::rgb(0x5c5c5c),
            tab_bar_bg: ColorRgba::rgb(0xf0f0f0),
            session_tab_ink: ColorRgba::rgb(0x5c5c5c),
            session_tab_hover_bg: ColorRgba::rgb(0xececec),
            session_tab_active_bg: ColorRgba::rgb(0xfafafa),
            session_tab_top_accent: None,
            icon_terminal_tab: ColorRgba::rgb(0xc8621b),
            icon_session: ColorRgba::rgb(0xc8621b),
            terminal_toolbar_bg: ColorRgba::rgb(0xfafafa),
            terminal_breadcrumb_bg: ColorRgba::rgb(0xffffff),
            terminal_breadcrumb_line: ColorRgba::rgb(0xc9c9c9),
            terminal_breadcrumb_ink: ColorRgba::rgb(0x5c5c5c),
            gutter_ink: ColorRgba::rgb(0xa3a3a3),
            gutter_time_ink: ColorRgba::rgb(0x9a9a9a),
            gutter_current: ColorRgba::rgb(0xc43c3c),
            gutter_picked: ColorRgba::rgb(0x111111),
            terminal_line_highlight: ColorRgba::rgba(0x0000000f),
            find_current_bg: ColorRgba::rgb(0xf0c84a),
            find_other_bg: ColorRgba::rgb(0xf6e7b4),
            tmux_line: ColorRgba::rgb(0xcfcfcf),
            tmux_focus_line: ColorRgba::rgb(0x6f8f00),

            accent_online: ColorRgba::rgb(0x6f8f00),
            status_online_glow: ColorRgba::rgba(0x6f8f0026),
            status_connecting: ColorRgba::rgb(0xe3a853),
            agent_blocked_ink: ColorRgba::rgb(0xc4314b),
            status_dot_offline: ColorRgba::rgb(0xb5b5b5),
            error_dot: ColorRgba::rgb(0xd9534f),
            link: ColorRgba::rgb(0x1f6fb2),
            tunnel_running: ColorRgba::rgb(0x5fae6e),

            session_quickbar_bg: ColorRgba::rgb(0xfafafa),
            row_ink: ColorRgba::rgb(0x333333),
            group_row_ink: ColorRgba::rgb(0x444444),
            group_row_hover_bg: ColorRgba::rgb(0xececec),
            tree_row_active_bg: ColorRgba::rgb(0xe3e3e3),
            tree_row_active_ink: ColorRgba::rgb(0x1e1e1e),
            filer_head_ink: ColorRgba::rgb(0x5c5c5c),
            filer_icon_ink: ColorRgba::rgb(0x7a7a7a),
            filer_selected_bg: ColorRgba::rgb(0xe3e3e3),

            mon_cpu: ColorRgba::rgb(0x3f7d52),
            mon_mem: ColorRgba::rgb(0x2f6a9a),
            mon_rx: ColorRgba::rgb(0x2f6a9a),
            mon_tx: ColorRgba::rgb(0xa5662a),
            mon_hot: ColorRgba::rgb(0xb43c34),
            mon_track: ColorRgba::rgb(0xe6e6e6),

            sender_play: ColorRgba::rgb(0x2f8a3a),
            sender_stop: ColorRgba::rgb(0xc0392b),
            sender_controls_ink: ColorRgba::rgb(0x5c5c5c),
            sender_field_bg: ColorRgba::rgb(0xf4f4f1),
            sender_field_line: ColorRgba::rgb(0xaaaaaa),
            sender_bg: ColorRgba::rgb(0xfafafa),
            sender_text_bg: ColorRgba::rgb(0xfafafa),

            menu_bg: ColorRgba::rgb(0xffffff),
            menu_line: ColorRgba::rgb(0xd4d4d4),
            menu_hover: ColorRgba::rgb(0xefefef),
            menu_shadow: ColorRgba::rgba(0x0000001f),
            menu_check: ColorRgba::rgb(0x6a6a6a),
            backdrop: ColorRgba::rgba(0x1e1e1e47),
            sb_thumb: ColorRgba::rgba(0x0000001c),
            sb_thumb_hover: ColorRgba::rgba(0x00000042),
            sb_thumb_active: ColorRgba::rgba(0x00000059),
        }
    }

    #[must_use]
    pub const fn gold() -> Self {
        let base = Self::dark();
        Self {
            page_bg: ColorRgba::rgb(0x141310),
            bg: ColorRgba::rgb(0x171613),
            chrome: ColorRgba::rgb(0x24211b),
            chrome_2: ColorRgba::rgb(0x1d1b17),
            panel: ColorRgba::rgb(0x1b1a17),
            panel_2: ColorRgba::rgb(0x151411),
            terminal: ColorRgba::rgb(0x171717),
            xterm_bg: ColorRgba::rgb(0x171717),
            line: ColorRgba::rgb(0x3b3529),
            line_soft: ColorRgba::rgb(0x2a2720),
            ink: ColorRgba::rgb(0xece5d5),
            ink_active: ColorRgba::rgb(0xf0d48a),
            agent_ink: ColorRgba::rgb(0xf0d48a),
            muted: ColorRgba::rgb(0x998f7a),
            faint: ColorRgba::rgb(0x5f584b),
            hover: ColorRgba::rgb(0x27231c),
            active: ColorRgba::rgb(0x352e21),
            violet: ColorRgba::rgb(0x8a6f35),

            control_bg: ColorRgba::rgb(0x181612),
            control_hover: ColorRgba::rgb(0x221f19),
            control_line: ColorRgba::rgb(0x3e372a),
            control_focus: ColorRgba::rgb(0xa88a45),
            control_text: ColorRgba::rgb(0xc9bfa9),
            segmented_track: ColorRgba::rgb(0x252016),
            segmented_line: ColorRgba::rgb(0x4a3e2a),
            segmented_selected: ColorRgba::rgb(0x3d3425),
            segmented_selected_line: ColorRgba::rgb(0x5b4b32),
            segmented_selected_ink: ColorRgba::rgb(0xf0ce72),
            placeholder: ColorRgba::rgb(0x89806d),
            caret: ColorRgba::rgb(0xece5d5),
            checkbox_mark: ColorRgba::rgb(0xd9b45a),
            checkbox_checked_line: ColorRgba::rgb(0x8a6f35),
            radio_dot: ColorRgba::rgb(0xd9b45a),
            stepper_disabled: ColorRgba::rgb(0x4e4638),
            stepper_normal: ColorRgba::rgb(0xb8aa8c),
            stepper_focus: ColorRgba::rgb(0xf6efe0),
            stepper_hover: ColorRgba::rgb(0xffffff),
            stepper_hover_bg: ColorRgba::rgb(0x302b21),
            filter_bg: ColorRgba::rgb(0x141310),
            filter_line: ColorRgba::rgb(0x2f2a20),
            focus_ring: ColorRgba::rgb(0xd9b45a),
            primary_button_bg: ColorRgba::rgb(0xd9b45a),
            primary_button_ink: ColorRgba::rgb(0x1a1408),
            primary_button_hover_bg: ColorRgba::rgb(0xf0d48a),

            dialog_title_bg: ColorRgba::rgb(0x221f25),
            dialog_title_ink: ColorRgba::rgb(0xc5af7e),
            dialog_category_bg: ColorRgba::rgb(0xb39557),
            dialog_category_ink: ColorRgba::rgb(0x1a1516),

            window_border: ColorRgba::rgb(0x5a4c30),
            window_chrome_line: ColorRgba::rgb(0x0d0c0a),
            window_chrome_ink: ColorRgba::rgb(0xcfc6b3),
            window_name_ink: ColorRgba::rgb(0xf0d48a),
            menu_bar_bg: ColorRgba::rgb(0x2b2314),
            menu_bar_line: ColorRgba::rgb(0x4a3f28),
            // Slightly lifted top and deeper bottom around the solid
            // `menu_bar_bg` (#2b2314) so the bar reads as lit from above.
            menu_bar_gradient: Some((ColorRgba::rgb(0x352b19), ColorRgba::rgb(0x211a0f))),
            menu_item_ink: ColorRgba::rgb(0xc3baa6),
            status_bar_bg: ColorRgba::rgb(0x1f1c17),
            status_bar_line: ColorRgba::rgb(0x4a3f28),
            status_bar_ink: ColorRgba::rgb(0xa89e88),
            status_theme_ink: ColorRgba::rgb(0xd9b45a),
            status_prefix_bg: ColorRgba::rgb(0xd9b45a),
            status_prefix_ink: ColorRgba::rgb(0x1a1408),
            split_handle_bg: ColorRgba::rgb(0x3b3529),
            split_handle_hover_bg: ColorRgba::rgb(0xd9b45a),

            pane_title_bg: ColorRgba::rgb(0x1d1b17),
            pane_title_ink: ColorRgba::rgb(0xa89e88),
            tab_bar_bg: ColorRgba::rgb(0x181713),
            session_tab_ink: ColorRgba::rgb(0xa0967f),
            session_tab_hover_bg: ColorRgba::rgb(0x27231c),
            session_tab_active_bg: ColorRgba::rgb(0x352e21),
            session_tab_top_accent: Some(ColorRgba::rgb(0xd9b45a)),
            icon_terminal_tab: ColorRgba::rgb(0xd9b45a),
            gutter_current: ColorRgba::rgb(0xe0bd5c),
            gutter_picked: ColorRgba::rgb(0xf6efe0),
            terminal_line_highlight: ColorRgba::rgba(0xe8bf5a14),
            find_current_bg: ColorRgba::rgb(0x9a7420),
            find_other_bg: ColorRgba::rgb(0x4a3d1c),
            tmux_line: ColorRgba::rgb(0x3b3529),

            tunnel_running: ColorRgba::rgb(0xd9b45a),
            session_quickbar_bg: ColorRgba::rgb(0x1a1814),
            group_row_hover_bg: ColorRgba::rgb(0x27231c),
            tree_row_active_bg: ColorRgba::rgb(0x352e21),
            tree_row_active_ink: ColorRgba::rgb(0xf0d48a),
            filer_head_ink: ColorRgba::rgb(0xa89e88),
            filer_selected_bg: ColorRgba::rgba(0xd9b45a24),
            link: ColorRgba::rgb(0xf0ce72),

            mon_cpu: ColorRgba::rgb(0xd9b45a),
            mon_mem: ColorRgba::rgb(0xb89a62),
            mon_rx: ColorRgba::rgb(0xd9b45a),
            mon_tx: ColorRgba::rgb(0x9c8a66),
            mon_hot: ColorRgba::rgb(0xc8664a),
            mon_track: ColorRgba::rgb(0x2a2720),

            menu_bg: ColorRgba::rgb(0x1d1b17),
            menu_line: ColorRgba::rgb(0x4a3f28),
            menu_hover: ColorRgba::rgb(0x2f291f),
            menu_shadow: ColorRgba::rgba(0x000000a6),
            menu_check: ColorRgba::rgb(0xd9b45a),
            sb_thumb: ColorRgba::rgba(0xd9b45a38),
            sb_thumb_hover: ColorRgba::rgba(0xd9b45a73),
            sb_thumb_active: ColorRgba::rgba(0xd9b45a99),
            sender_field_bg: ColorRgba::rgb(0x181612),
            sender_field_line: ColorRgba::rgb(0x544935),
            ..base
        }
    }
}

/// 16-color Monokai ANSI palette + cursor/selection/256-color expansion from `MetroTerm/src/lib/terminal/scheme.ts`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalScheme {
    pub background: ColorRgba,
    pub foreground: ColorRgba,
    pub cursor: ColorRgba,
    pub cursor_accent: ColorRgba,
    pub selection_bg: ColorRgba,
    pub selection_inactive_bg: ColorRgba,
    pub ansi: [ColorRgba; 16],
}

impl TerminalScheme {
    /// `MetroTerm Dark` — cursor matches Dark theme's neutral monochrome ink/caret (`#dedede`).
    #[must_use]
    pub const fn dark() -> Self {
        Self {
            background: ColorRgba::rgb(0x171717),
            foreground: ColorRgba::rgb(0xf8f8f2),
            cursor: ColorRgba::rgb(0xdedede),
            cursor_accent: ColorRgba::rgb(0x171717),
            selection_bg: ColorRgba::rgba(0xf8f8f255),
            selection_inactive_bg: ColorRgba::rgba(0xf8f8f22a),
            ansi: [
                ColorRgba::rgb(0x333333), // 0 black
                ColorRgba::rgb(0xc4265e), // 1 red
                ColorRgba::rgb(0x86b42b), // 2 green
                ColorRgba::rgb(0xb3b42b), // 3 yellow
                ColorRgba::rgb(0x6a7ec8), // 4 blue
                ColorRgba::rgb(0x8c6bc8), // 5 magenta
                ColorRgba::rgb(0x56adbc), // 6 cyan
                ColorRgba::rgb(0xe3e3dd), // 7 white
                ColorRgba::rgb(0x666666), // 8 brightBlack
                ColorRgba::rgb(0xf92672), // 9 brightRed
                ColorRgba::rgb(0xa6e22e), // 10 brightGreen
                ColorRgba::rgb(0xe2e22e), // 11 brightYellow
                ColorRgba::rgb(0x819aff), // 12 brightBlue
                ColorRgba::rgb(0xae81ff), // 13 brightMagenta
                ColorRgba::rgb(0x66d9ef), // 14 brightCyan
                ColorRgba::rgb(0xf8f8f2), // 15 brightWhite
            ],
        }
    }

    #[must_use]
    pub const fn gold() -> Self {
        let mut s = Self::dark();
        s.background = ColorRgba::rgb(0x171717);
        s.cursor = ColorRgba::rgb(0xd9b45a);
        s.cursor_accent = ColorRgba::rgb(0x171717);
        s
    }

    /// Light palette based on MetroTerm, with a neutral cursor matching the light UI caret.
    #[must_use]
    pub const fn light() -> Self {
        Self {
            background: ColorRgba::rgb(0xfafafa),
            foreground: ColorRgba::rgb(0x1e1e1e),
            cursor: ColorRgba::rgb(0x333333),
            cursor_accent: ColorRgba::rgb(0xfafafa),
            selection_bg: ColorRgba::rgba(0x1e1e1e30),
            selection_inactive_bg: ColorRgba::rgba(0x1e1e1e1a),
            ansi: [
                ColorRgba::rgb(0x1e1e1e),
                ColorRgba::rgb(0xc4265e),
                ColorRgba::rgb(0x5c8a00),
                ColorRgba::rgb(0x8a7f00),
                ColorRgba::rgb(0x3d55c4),
                ColorRgba::rgb(0x7a4fc4),
                ColorRgba::rgb(0x1a8296),
                ColorRgba::rgb(0x6e6e6e),
                ColorRgba::rgb(0x5c5c5c),
                ColorRgba::rgb(0xd81b60),
                ColorRgba::rgb(0x669900),
                ColorRgba::rgb(0x968a00),
                ColorRgba::rgb(0x4762d6),
                ColorRgba::rgb(0x8a5cd6),
                ColorRgba::rgb(0x1690a8),
                ColorRgba::rgb(0x3a3a3a),
            ],
        }
    }

    /// Expands the 16 ANSI colors into a complete 256-color xterm palette for `alacritty_terminal`.
    #[must_use]
    pub fn palette_256(&self) -> [ColorRgba; 256] {
        let mut table = [ColorRgba::rgb(0x000000); 256];
        table[..16].copy_from_slice(&self.ansi);

        const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
        for (idx, slot) in table.iter_mut().enumerate().take(232).skip(16) {
            let n = idx - 16;
            let r = LEVELS[(n / 36) % 6];
            let g = LEVELS[(n / 6) % 6];
            let b = LEVELS[n % 6];
            *slot = ColorRgba { r, g, b, a: 0xFF };
        }
        for (idx, slot) in table.iter_mut().enumerate().skip(232) {
            let v = (8 + (idx - 232) * 10) as u8;
            *slot = ColorRgba {
                r: v,
                g: v,
                b: v,
                a: 0xFF,
            };
        }
        table
    }
}

/// Unified theme bundle pairing UI tokens, terminal ANSI scheme, and sharp Metro metrics.
#[derive(Clone, Debug, PartialEq)]
pub struct MetroTheme {
    pub mode: MetroThemeMode,
    pub ui: UiTokens,
    pub terminal: TerminalScheme,
    pub metrics: MetroMetrics,
}

impl MetroTheme {
    #[must_use]
    pub fn for_mode(mode: MetroThemeMode) -> Self {
        let (ui, terminal) = match mode {
            MetroThemeMode::Dark => (UiTokens::dark(), TerminalScheme::dark()),
            MetroThemeMode::Light => (UiTokens::light(), TerminalScheme::light()),
            MetroThemeMode::Gold => (UiTokens::gold(), TerminalScheme::gold()),
        };
        Self {
            mode,
            ui,
            terminal,
            metrics: MetroMetrics::default(),
        }
    }
}

impl Default for MetroTheme {
    fn default() -> Self {
        Self::for_mode(MetroThemeMode::Dark)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharp_metro_metrics_match_specification() {
        let m = MetroMetrics::default();
        assert_eq!(m.corner_radius, 0.0);
        assert_eq!(m.left_panel_default_width, 340.0);
        assert_eq!(m.right_panel_default_width, 280.0);
        assert_eq!(m.status_bar_height, 26.0);
        assert_eq!(m.sender_min_height, 90.0);
        assert_eq!(m.splitter_hairline, 4.0);
    }

    #[test]
    fn theme_cycle_and_tokens_cover_dark_light_gold() {
        let dark = MetroTheme::for_mode(MetroThemeMode::Dark);
        assert_eq!(dark.ui.terminal, ColorRgba::rgb(0x171717));
        assert_eq!(dark.ui.xterm_bg, dark.terminal.background);
        assert_eq!(dark.terminal.cursor_accent, dark.terminal.background);
        assert_eq!(dark.terminal.ansi[10], ColorRgba::rgb(0xa6e22e));
        assert_eq!(dark.terminal.ansi[14], ColorRgba::rgb(0x66d9ef));
        assert_eq!(
            dark.mode.keyword_color(KeywordKind::Number),
            ColorRgba::rgb(0xae81ff)
        );
        assert_eq!(
            dark.mode.keyword_color(KeywordKind::Time),
            ColorRgba::rgb(0xa6e22e)
        );
        assert_eq!(dark.terminal.cursor, dark.ui.caret);
        assert_eq!(dark.ui.split_handle_bg, ColorRgba::rgb(0x2a2a2a));
        assert!(dark.ui.menu_shadow.a > 0);
        assert!(dark.ui.sb_thumb.a < dark.ui.sb_thumb_hover.a);
        assert!(dark.ui.sb_thumb_hover.a < dark.ui.sb_thumb_active.a);
        assert!(dark.ui.session_tab_top_accent.is_none());
        assert!(dark.ui.menu_bar_gradient.is_none());

        let light = MetroTheme::for_mode(dark.mode.next());
        assert_eq!(light.mode, MetroThemeMode::Light);
        assert_eq!(light.ui.panel, ColorRgba::rgb(0xfafafa));
        assert_eq!(light.terminal.cursor, light.ui.caret);
        // At rest, match the neighboring subtle border; hovering or
        // dragging darkens the handle to make the interaction visible.
        assert_eq!(light.ui.split_handle_bg, light.ui.line_soft);
        assert_eq!(light.ui.split_handle_bg, light.ui.menu_bar_line);
        assert_eq!(light.ui.split_handle_hover_bg, ColorRgba::rgb(0xb8b8b8));
        assert!(light.ui.split_handle_hover_bg.r < light.ui.split_handle_bg.r);
        assert!(light.ui.menu_shadow.a > 0);
        assert!(!light.mode.is_dark());
        assert!(light.ui.menu_bar_gradient.is_none());

        let gold = MetroTheme::for_mode(light.mode.next());
        assert_eq!(gold.mode, MetroThemeMode::Gold);
        assert_eq!(gold.ui.split_handle_bg, gold.ui.line);
        assert_eq!(gold.terminal.cursor, ColorRgba::rgb(0xd9b45a));
        assert_eq!(
            gold.ui.session_tab_top_accent,
            Some(ColorRgba::rgb(0xd9b45a))
        );
        assert_eq!(
            gold.ui.menu_bar_gradient,
            Some((ColorRgba::rgb(0x352b19), ColorRgba::rgb(0x211a0f)))
        );
        assert_eq!(gold.mode.next(), MetroThemeMode::Dark);
    }

    #[test]
    fn ui_text_colors_follow_theme_palettes() {
        let dark = UiTokens::dark();
        assert_eq!(dark.ink, ColorRgba::rgb(0xdedede));
        assert_eq!(dark.control_text, ColorRgba::rgb(0xbcbcbc));
        assert_eq!(dark.row_ink, ColorRgba::rgb(0xb9b9b9));
        let light = UiTokens::light();
        assert_eq!(light.ink, ColorRgba::rgb(0x1e1e1e));
        assert_eq!(light.row_ink, ColorRgba::rgb(0x333333));
        let gold = UiTokens::gold();
        assert_eq!(gold.ink, ColorRgba::rgb(0xece5d5));
        assert_eq!(gold.control_text, ColorRgba::rgb(0xc9bfa9));
        assert_eq!(gold.row_ink, ColorRgba::rgb(0xb9b9b9));
    }

    fn luminance(c: ColorRgba) -> f64 {
        let linear = |v: u8| {
            let s = f64::from(v) / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
    }
    fn contrast(fg: ColorRgba, bg: ColorRgba) -> f64 {
        let (a, b) = (luminance(fg), luminance(bg));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn original_light_text_and_ansi_remain_readable() {
        let light = MetroTheme::for_mode(MetroThemeMode::Light);
        assert_eq!(light.ui.terminal, light.terminal.background);
        assert_eq!(light.ui.xterm_bg, light.terminal.background);
        assert!(contrast(light.ui.ink, light.ui.panel) >= 7.0);
        assert!(contrast(light.terminal.cursor, light.terminal.background) >= 7.0);
        assert_eq!(light.terminal.cursor.r, light.terminal.cursor.g);
        assert_eq!(light.terminal.cursor.g, light.terminal.cursor.b);
        assert!(contrast(light.ui.muted, light.ui.panel) >= 4.5);
        assert!(contrast(light.ui.primary_button_ink, light.ui.primary_button_bg) >= 4.5);
        for color in light.terminal.ansi {
            assert!(
                contrast(color, light.terminal.background) >= 2.8,
                "ANSI color {} lacks contrast",
                color.to_css_hex()
            );
        }
    }

    #[test]
    fn placeholders_are_secondary_but_legible_on_form_fields() {
        for mode in MetroThemeMode::ALL {
            let ui = MetroTheme::for_mode(mode).ui;
            assert_ne!(ui.placeholder, ui.ink);
            assert!(contrast(ui.placeholder, ui.control_bg) >= 3.0);
            assert!(contrast(ui.placeholder, ui.filter_bg) >= 3.0);
            assert!(contrast(ui.ink, ui.control_bg) > contrast(ui.placeholder, ui.control_bg));
        }
    }

    #[test]
    fn light_palette_matches_original_metroterm() {
        let ui = UiTokens::light();
        let terminal = TerminalScheme::light();
        assert_eq!(ui.bg, ColorRgba::rgb(0xf3f3f3));
        assert_eq!(ui.chrome, ColorRgba::rgb(0xe8e8e8));
        assert_eq!(ui.panel, ColorRgba::rgb(0xfafafa));
        assert_eq!(ui.panel_2, ColorRgba::rgb(0xf0f0f0));
        assert_eq!(ui.control_bg, ColorRgba::rgb(0xffffff));
        assert_eq!(ui.accent_online, ColorRgba::rgb(0x6f8f00));
        assert_eq!(ui.icon_terminal_tab, ColorRgba::rgb(0xc8621b));
        assert_eq!(ui.find_current_bg, ColorRgba::rgb(0xf0c84a));
        assert_eq!(ui.sender_field_bg, ColorRgba::rgb(0xf4f4f1));
        assert_eq!(terminal.background, ColorRgba::rgb(0xfafafa));
        assert_eq!(terminal.cursor, ui.caret);
        assert_eq!(terminal.ansi[1], ColorRgba::rgb(0xc4265e));
        assert_eq!(terminal.ansi[10], ColorRgba::rgb(0x669900));
    }

    #[test]
    fn palette_256_builds_cube_and_grayscale() {
        let p = TerminalScheme::dark().palette_256();
        assert_eq!(p[1], ColorRgba::rgb(0xc4265e));
        assert_eq!(p[16], ColorRgba::rgb(0x000000));
        assert_eq!(p[231], ColorRgba::rgb(0xffffff));
        assert_eq!(p[232].r, 8);
        assert_eq!(p[255].r, 238);
    }

    #[test]
    fn segmented_neutral_palettes_follow_their_themes() {
        let dark = UiTokens::dark();
        let light = UiTokens::light();
        for ui in [dark, light] {
            for color in [
                ui.segmented_track,
                ui.segmented_line,
                ui.segmented_selected,
                ui.segmented_selected_line,
                ui.segmented_selected_ink,
            ] {
                assert_eq!(color.r, color.g);
                assert_eq!(color.g, color.b);
            }
            assert_eq!(ui.segmented_selected_ink, ui.ink_active);
        }
        assert!(dark.segmented_selected.r > dark.segmented_track.r);
        assert!(light.segmented_selected.r > light.segmented_track.r);
        assert_eq!(
            UiTokens::gold().segmented_selected_ink,
            ColorRgba::rgb(0xf0ce72)
        );
    }

    #[test]
    fn dark_form_fields_share_the_same_border_color() {
        let dark = UiTokens::dark();
        assert_eq!(dark.control_line, ColorRgba::rgb(0x383838));
        assert_eq!(dark.filter_line, dark.control_line);
        assert_eq!(dark.sender_field_line, dark.control_line);
        assert_eq!(dark.control_focus, ColorRgba::rgb(0x626262));
    }

    #[test]
    fn dark_and_light_form_tokens_avoid_orange_and_stepper_has_three_tiers() {
        let dark = UiTokens::dark();
        // Dark theme caret, checkbox, and radio tokens must be neutral grays (never orange).
        for c in [
            dark.caret,
            dark.checkbox_mark,
            dark.checkbox_checked_line,
            dark.radio_dot,
        ] {
            assert_eq!(c.r, c.g);
            assert_eq!(c.g, c.b);
        }
        // Stepper luminance progression: disabled < normal < focus <= hover on dark; reversed on light.
        assert!(dark.stepper_disabled.r < dark.stepper_normal.r);
        assert!(dark.stepper_normal.r < dark.stepper_focus.r);
        assert!(dark.stepper_focus.r <= dark.stepper_hover.r);

        let light = UiTokens::light();
        assert!(light.stepper_disabled.r > light.stepper_normal.r);
        assert!(light.stepper_normal.r > light.stepper_focus.r);
        assert!(light.stepper_focus.r >= light.stepper_hover.r);
        assert_ne!(dark.window_border, light.window_border);
    }

    #[test]
    fn sender_field_bg_and_terminal_font_are_correct() {
        for mode in [MetroThemeMode::Dark, MetroThemeMode::Gold] {
            let theme = MetroTheme::for_mode(mode);
            assert_eq!(theme.ui.sender_field_bg, theme.ui.control_bg);
        }
        assert_eq!(UiTokens::light().sender_field_bg, ColorRgba::rgb(0xf4f4f1));
        let metrics = MetroMetrics::default();
        assert!((metrics.terminal_font_size - 13.0).abs() < f32::EPSILON);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GutterMode {
    Hidden,
    LineNumbers,
    Timestamps,
    #[default]
    DualTimeAndLine,
}

impl GutterMode {
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::DualTimeAndLine => Self::LineNumbers,
            Self::LineNumbers => Self::Timestamps,
            Self::Timestamps => Self::Hidden,
            Self::Hidden => Self::DualTimeAndLine,
        }
    }

    /// English catalog key; the app layer translates it with `term_i18n::tr`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::DualTimeAndLine => "Timestamps and line numbers",
            Self::LineNumbers => "Line numbers only",
            Self::Timestamps => "Timestamps only",
            Self::Hidden => "Hide gutter",
        }
    }
}
