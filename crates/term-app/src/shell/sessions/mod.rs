use super::*;

mod auth;

mod keys;
mod tabs;
mod windows;

// These labels are application-owned; user-provided names are interpolated only
// after translating the surrounding template and are never passed to the catalog.
impl Workbench {
    pub(in crate::shell) fn panel_label(&self, view: DockPanelView) -> &'static str {
        self.panel_registry.label(view)
    }
}

#[cfg(test)]
pub(in crate::shell) fn workspace_tooltip(name: &str, count: usize) -> String {
    i18n(if count == 1 {
        "{name} · {count} tab; right-click to manage"
    } else {
        "{name} · {count} tabs; right-click to manage"
    })
    .replace("{count}", &count.to_string())
    .replace("{name}", name)
}

pub(in crate::shell) fn is_tmux_command(key: &str, modifiers: &gpui::Modifiers) -> bool {
    if modifiers.platform || (modifiers.control && modifiers.alt) {
        return false;
    }
    if modifiers.shift && key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() {
        return false;
    }
    if modifiers.control || modifiers.alt {
        return !modifiers.shift
            && ((modifiers.control && key == "b") || SplitDirection::from_key(key).is_some());
    }
    matches!(
        key,
        "%" | "percent"
            | "\""
            | "quotedbl"
            | "!"
            | "exclam"
            | "z"
            | "x"
            | "n"
            | "p"
            | "o"
            | ";"
            | "semicolon"
            | "{"
            | "braceleft"
            | "}"
            | "braceright"
            | "&"
            | "ampersand"
            | ","
            | "comma"
            | "c"
            | "0"
            | "1"
            | "2"
            | "3"
            | "4"
            | "5"
            | "6"
            | "7"
            | "8"
            | "9"
    ) || SplitDirection::from_key(key).is_some()
}
