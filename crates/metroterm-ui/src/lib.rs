//! Shared MetroTerm GPUI components; business state and actions stay with callers.
use gpui::{Hsla, rgba};
use metroterm_theme::ColorRgba;

pub mod button;
pub mod design;
pub mod dialog;
pub mod form;
pub mod icons;
pub mod ime;
pub mod menu;
pub mod motion;
pub mod scrollbar;
pub mod select_scroll;
pub mod status;
pub mod tabs;
pub mod table;
pub(crate) mod text_edit;
pub mod tooltip;
pub use button::*;
pub use design::*;
pub use dialog::*;
pub use form::*;
pub use icons::{IconAssets, IconName, create_icon, icon};
pub use ime::create_ime_anchor;
pub use menu::*;
pub use motion::*;
pub use scrollbar::*;
pub use select_scroll::*;
pub use status::*;
pub use tabs::*;
pub use table::*;
pub use text_edit::*;
pub use tooltip::*;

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
    use metroterm_theme::{MetroTheme, MetroThemeMode};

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
