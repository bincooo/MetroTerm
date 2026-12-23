//! Shared MetroTerm GPUI components; business state and actions stay with callers.
use gpui::{Hsla, rgba};
use term_theme::ColorRgba;

pub mod button;
pub mod caret;
pub mod design;
pub mod dialog;
pub mod form;
pub mod icon;
pub mod ime;
pub mod menu;
pub mod motion;
pub mod panel;
pub mod scrollbar;
pub mod select_scroll;
pub mod status;
// Keep the original order (table before tab); rustfmt sorts alphabetically.
#[rustfmt::skip]
pub mod table;
pub mod tab;
pub(crate) mod text_edit;
pub mod tooltip;
pub use button::{
    MetroDialogButton, create_dialog_danger_button, create_dialog_primary_button,
    create_dialog_secondary_button, create_icon_button, create_primary_button,
    create_window_close_button,
};
pub use caret::{CaretBlink, CaretFocus, caret_visible, visible_selection};
pub use design::{
    METRO_DIALOG_FOOTER_HEIGHT, METRO_DIALOG_HORIZONTAL_INSET, METRO_DIALOG_TITLE_HEIGHT,
    METRO_SEGMENTED_HEIGHT, MetroDesignColors, MetroDesignMetrics, MetroDesignTokens,
};
pub use dialog::{
    create_dialog_body, create_dialog_content, create_dialog_embedded_titlebar,
    create_dialog_footer, create_dialog_padded_content, create_dialog_scroll_content,
    create_dialog_titlebar, create_info_row, dialog_border, dialog_surface,
};
pub use form::{
    FORM_CARET_HEIGHT, FORM_CARET_WIDTH, METRO_COMPACT_FORM_HEIGHT, METRO_HINT_TEXT_SIZE,
    METRO_SELECT_GAP, METRO_SELECT_MENU_PADDING, METRO_SELECT_ROW_HEIGHT, NumberStepperColors,
    SWITCH_HIT_PADDING, SWITCH_THUMB_SIZE, SWITCH_TRACK_HEIGHT, SWITCH_TRACK_INSET,
    SWITCH_TRACK_WIDTH, SelectTriggerConfig, TextViewport, create_checkbox, create_form_field,
    create_form_hint, create_form_label, create_form_preview, create_form_readonly_select,
    create_form_readonly_slider, create_form_section, create_form_text_input,
    create_input_icon_slot, create_number_field, create_number_step, create_number_stepper,
    create_number_value_area, create_password_eye_slot, create_positioned_select_menu,
    create_radio, create_scrolling_text_hitbox, create_segmented_group, create_segmented_option,
    create_select_indicator, create_select_menu, create_select_menu_height,
    create_select_menu_height_at_scale, create_select_option, create_select_popup_rect,
    create_select_popup_rect_fit, create_select_requested_height, create_select_trigger,
    create_select_trigger_configured, create_select_value, create_settings_fieldset, create_switch,
    number_stepper_arrow_color, number_stepper_colors, render_form_text, render_number_value,
};
pub use icon::{IconAssets, IconName, create_icon, icon};
pub use ime::{ImeTextField, clamped_caret_bounds, create_ime_anchor, estimated_text_width};
pub use menu::{
    METRO_MENU_ICON_SIZE, METRO_MENU_PANEL_BORDER, METRO_MENU_PANEL_PADDING, METRO_MENU_ROW_HEIGHT,
    METRO_MENU_SEPARATOR_HEIGHT, METRO_POPUP_SHADOW_INSET, create_compact_menu_shadow,
    create_drag_preview, create_floating_menu_shadows, create_icon_menu_row, create_menu_panel,
    create_menu_panel_height, create_menu_panel_height_at_scale, create_menu_row,
    create_menu_scroll_content, create_menu_separator, create_native_menu_panel,
    create_popup_shadow, create_positioned_menu_panel,
};
pub use motion::{
    MIN_LOOP_PERIOD, light_sweep_bar, lighten, loop_motion, shimmer_highlights, shimmer_text,
    sweep_left,
};
pub use panel::{
    PANEL_FILTER_BAR_PADDING, PANEL_FILTER_ICON_SIZE, PANEL_FILTER_INPUT_HEIGHT,
    create_panel_filter_bar, create_panel_filter_indicator, create_panel_filter_input,
};
pub use scrollbar::{ScrollbarGeometry, create_panel_scrollbar, create_scrollbar_geometry};
pub use select_scroll::{SelectScrollState, create_select_scroll_area};
pub use status::{create_meter, create_status_shortcut_badge, create_status_workspace_width_limit};
// Keep the original order (table before tab); rustfmt sorts alphabetically.
#[rustfmt::skip]
pub use table::{
    MetroTableColumn, create_table_cell, create_table_header, create_table_header_cell,
    create_table_resizer, create_table_row,
};
pub use tab::{create_tab_bar, create_tab_close_button, create_tab_item, create_tab_title};
pub use text_edit::{
    EditableTextColors, ImeEdit, TextEdit, byte_to_utf16, clamp_selection, commit_ime_edit,
    ime_replacement_range, line_end, line_start, next_grapheme, next_word, previous_grapheme,
    previous_word, render_editable_text, utf16_range, utf16_to_byte,
};
pub use tooltip::{
    METRO_COMPACT_SHADOW_INSET, METRO_TOOLTIP_DELAY, MetroTooltip, create_compact_popup_shadow,
    dismiss_metro_tooltips, with_metro_table_tooltip, with_metro_tooltip,
};

static UI_FONT_OVERRIDE: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);
static RESOLVED_UI_FONT: std::sync::RwLock<Option<(String, Option<gpui::SharedString>)>> =
    std::sync::RwLock::new(None);

/// Set the selected UI family without affecting terminal glyph fonts.
pub fn set_ui_font_family(font: Option<String>) {
    *UI_FONT_OVERRIDE.write().unwrap_or_else(|e| e.into_inner()) = font;
    *RESOLVED_UI_FONT.write().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Current explicit family, if one is selected.
#[must_use]
pub fn ui_font_family_override() -> Option<gpui::SharedString> {
    UI_FONT_OVERRIDE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|font| gpui::SharedString::from(font.clone()))
}

/// Resolve an explicit family once per setting, falling back when it is not installed.
/// Setting the family again invalidates the cache so newly available fonts can be used.
pub fn resolve_ui_font_override(window: &gpui::Window) -> Option<gpui::SharedString> {
    let requested = ui_font_family_override()?;
    if let Some((name, result)) = RESOLVED_UI_FONT
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        && name == requested.as_ref()
    {
        return result.clone();
    }
    let result = window
        .text_system()
        .all_font_names()
        .into_iter()
        .find(|name| name.eq_ignore_ascii_case(requested.as_ref()))
        .map(gpui::SharedString::from);
    *RESOLVED_UI_FONT.write().unwrap_or_else(|e| e.into_inner()) =
        Some((requested.to_string(), result.clone()));
    result
}

/// Scale ordinary UI text independently of terminal glyphs.
static UI_FONT_SIZE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(13);

/// Update the UI base size; invalid settings are clamped to the compact layout range.
pub fn set_ui_font_size(size: u32) {
    UI_FONT_SIZE.store(size.clamp(10, 16), std::sync::atomic::Ordering::Relaxed);
}

/// Scale a default UI text size by the configured base size.
#[must_use]
pub fn ui_text_size(default: f32) -> gpui::Pixels {
    gpui::px(default * UI_FONT_SIZE.load(std::sync::atomic::Ordering::Relaxed) as f32 / 12.0)
}

/// Convert a theme RGBA token to the GPUI color representation.
#[must_use]
pub fn to_hsla(c: ColorRgba) -> Hsla {
    rgba(c.to_rgba_u32()).into()
}

/// Mask character rendered in password fields and used for caret/hit testing.
/// Keep this a single-byte character so masked offsets stay simple.
pub const PASSWORD_MASK: char = '*';

/// Masked display text for a password value.
#[must_use]
pub fn masked_text(value: &str) -> String {
    PASSWORD_MASK.to_string().repeat(value.chars().count())
}

/// Byte offset of `byte` in the masked display text for `value`.
#[must_use]
pub fn masked_offset(value: &str, byte: usize) -> usize {
    value[..byte].chars().count() * PASSWORD_MASK.len_utf8()
}

/// Horizontal inset shared by text inputs and select triggers. Leading icons
/// begin here; trailing icons end here.
pub const METRO_INPUT_INSET: f32 = 8.0;
/// Width of the leading/trailing icon slot inside an input. Trailing slots
/// right-align their icon so its edge matches the input's right inset.
pub const METRO_INPUT_ICON_BOX: f32 = 22.0;
/// Gap between a leading icon and the text inside a form control.
pub const METRO_INPUT_ICON_GAP: f32 = 6.0;

/// Small intra-field gap, used for tightly related label and input elements.
pub const METRO_SPACE_TIGHT: f32 = 4.0;
/// Default gap between adjacent actions or related elements.
pub const METRO_SPACE_RELATED: f32 = 8.0;
/// Gap between separate form groups in dialog bodies.
pub const METRO_SPACE_GROUP: f32 = 16.0;

#[cfg(test)]
mod public_create_api_tests {
    use super::*;
    use term_theme::{MetroTheme, MetroThemeMode};

    #[test]
    fn stateful_icon_and_geometry_functions_are_exported_with_create_names() {
        let ui = MetroTheme::for_mode(MetroThemeMode::Dark).ui;
        let _: gpui::Stateful<gpui::Div> = create_primary_button("primary", &ui);
        let _: gpui::Stateful<gpui::Div> = create_select_trigger("trigger", &ui, false);
        let _: gpui::Stateful<gpui::Div> = create_select_menu("menu", &ui);
        let _: gpui::Stateful<gpui::Div> = create_select_option("option", &ui, false);
        let _: gpui::Stateful<gpui::Div> = create_switch("switch", true, &ui);
        let _: gpui::Svg = create_icon(IconName::Folder, 14.0, to_hsla(ui.ink));
        assert!(create_select_menu_height(3) > 0.0);
        assert_eq!(
            create_select_requested_height(3, None),
            create_select_menu_height(3)
        );
        let _: (f32, f32, f32, bool) = create_select_popup_rect(0.0, 0.0, 100.0, 26.0, 50.0, 500.0);
    }

    #[test]
    fn div_constructors_are_exported_with_create_names() {
        let ui = MetroTheme::for_mode(MetroThemeMode::Dark).ui;
        let _: gpui::Div = create_dialog_body();
        let _: gpui::Div = create_dialog_content();
        let _: gpui::Div = create_dialog_footer(&ui);
        let _: gpui::Div = create_dialog_embedded_titlebar(&ui, "Category", "Title", gpui::div());
        let _: gpui::Div = create_dialog_padded_content();
        let _: gpui::Div = create_drag_preview("Example", IconName::Folder, &ui);
        let _: gpui::Div = create_menu_separator(&ui);
        let _: gpui::Div = create_form_section();
        let _: gpui::Div = create_form_label("Label", &ui);
        let _: gpui::Div = create_form_hint("Hint", &ui);
        let _: gpui::Div = create_form_readonly_select("Value", &ui);
        let _: gpui::Div = create_input_icon_slot();
        let _: gpui::Div = create_segmented_group(&ui);
        let _: gpui::Div = create_form_preview(&ui);
        let _: gpui::Div = create_form_readonly_slider("Value", &ui);
        let _: gpui::Div = create_number_value_area();
        let _: gpui::Div = create_number_stepper(16.0, to_hsla(ui.line), to_hsla(ui.control_bg));
    }
}
