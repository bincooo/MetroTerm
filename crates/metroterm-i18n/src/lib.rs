//! English-first UI localization. Translate only application-owned text, never user data.
mod catalog;
use serde::{Deserialize, Serialize};
use std::{cell::Cell, collections::HashMap, sync::OnceLock};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    English,
    Chinese,
}
thread_local! { static UI_LANGUAGE: Cell<Language> = const { Cell::new(Language::English) }; }

/// Sets the language on the UI thread. The caller owns persistence and refresh.
pub fn set_language(language: Language) {
    UI_LANGUAGE.with(|value| value.set(language));
}
#[must_use]
pub fn language() -> Language {
    UI_LANGUAGE.with(Cell::get)
}
/// Translate an English application message to Chinese; missing entries fall back to English.
#[must_use]
pub fn translate(language: Language, english: &str) -> &str {
    match language {
        Language::English => english,
        Language::Chinese => catalog::chinese(english).unwrap_or(english),
    }
}
#[must_use]
pub fn tr(english: &str) -> &str {
    translate(language(), english)
}

/// Bridge for legacy application-owned Chinese labels. The catalog remains English → Chinese;
/// new call sites should pass English keys to `tr`. Never call this on user-supplied data.
#[must_use]
pub fn tr_legacy(text: &str) -> &str {
    static REVERSE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    let english = REVERSE
        .get_or_init(|| catalog::ENTRIES.iter().map(|&(en, zh)| (zh, en)).collect())
        .get(text)
        .copied()
        .unwrap_or(text);
    tr(english)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn english_keys_translate_to_chinese_and_fall_back_to_english() {
        assert_eq!(translate(Language::English, "C header"), "C header");
        assert_eq!(translate(Language::Chinese, "C header"), "C 头文件");
        assert_eq!(translate(Language::Chinese, "Settings"), "设置");
        assert_eq!(
            translate(Language::Chinese, "untranslated-key"),
            "untranslated-key"
        );
    }
    #[test]
    fn languages_serialize_and_legacy_missing_field_defaults_to_english() {
        assert_eq!(Language::default(), Language::English);
        assert_eq!(
            serde_json::to_string(&Language::English).unwrap(),
            "\"english\""
        );
        assert_eq!(
            serde_json::from_str::<Language>("\"chinese\"").unwrap(),
            Language::Chinese
        );
        #[derive(Deserialize)]
        struct LegacyConfig {
            #[serde(default)]
            language: Language,
        }
        assert_eq!(
            serde_json::from_str::<LegacyConfig>("{}").unwrap().language,
            Language::English
        );
    }
    #[test]
    fn compatibility_bridge_is_ui_thread_local_and_preserves_unknowns() {
        set_language(Language::English);
        assert_eq!(tr_legacy("C 头文件"), "C header");
        assert_eq!(tr_legacy("监视器"), "Monitor");
        assert_eq!(tr("Theme"), "Theme");
        set_language(Language::Chinese);
        assert_eq!(tr_legacy("C 头文件"), "C 头文件");
        assert_eq!(tr("Theme"), "主题");
        assert_eq!(tr("Monitor"), "监视器");
        assert_eq!(tr_legacy("unknown"), "unknown");
    }
    #[test]
    fn sender_and_session_owned_messages_have_both_languages() {
        for (english, chinese) in [
            ("Current Session", "当前会话"),
            ("Select Sessions", "选择多个会话"),
            ("All Open Sessions", "所有打开的会话"),
            ("Local", "本地"),
            ("Shell", "Shell"),
            ("Default shell ($SHELL)", "默认 Shell（$SHELL）"),
            ("Running", "运行中"),
            ("Close", "关闭对话框"),
            ("Backend", "后端"),
            ("Runtime", "运行环境"),
            ("Sessions", "会话类型"),
        ] {
            assert_eq!(translate(Language::English, english), english);
            assert_eq!(translate(Language::Chinese, english), chinese);
        }
    }
    #[test]
    fn tooltip_owned_labels_have_english_and_chinese_translations() {
        for key in [
            "{menu} menu",
            "Close {panel} tab",
            "Open {panel} here",
            "Sort by {column}",
            "{name} · {count} tab; right-click to manage",
            "{name} · {count} tabs; right-click to manage",
            "Switch interface theme (current: {theme})",
            "Gold theme",
            "Remove from favorites",
            "Add this session to favorites",
            "Remove this session from favorites",
            "Follow terminal folder: on",
            "Follow terminal folder: off",
            "Click to stop this port forwarding tunnel",
            "Click to start this port forwarding tunnel",
            "Click to send this snippet to the current terminal",
            "Switch shortcut routing mode",
            "Lock screen (right-click to set password)",
            "Previous match (Shift+Enter)",
            "Next match (Enter)",
            "Toggle highlighting all matches",
            "Close find bar (Esc)",
            "Name",
            "Modified",
            "Type",
            "Size",
            "Permissions",
            "Owner",
            "Group",
            "Filter processes",
            "Clear search",
            "Close process search",
            "Resume sampling",
            "Pause sampling",
        ] {
            assert_eq!(translate(Language::English, key), key);
            assert_ne!(
                translate(Language::Chinese, key),
                key,
                "missing tooltip translation: {key}"
            );
        }
    }

    #[test]
    fn catalog_keys_and_values_are_unique() {
        // Chinese has no letter case or plural inflection, so mirror labels
        // (ALL-CAPS lock dialogs vs sentence-case dialogs) and true synonyms
        // deliberately share one translation; everything else must be unique.
        const SHARED_TRANSLATIONS: &[(&str, &str)] = &[
            ("Set…", "Settings…"),
            ("Mode", "Modes"),
            ("Filer", "Files"),
            ("New workspace", "New Window"),
        ];
        let mut keys = std::collections::HashSet::new();
        let mut owners: std::collections::HashMap<&str, Vec<&str>> =
            std::collections::HashMap::new();
        for &(en, zh) in catalog::ENTRIES {
            assert!(keys.insert(en), "duplicate English key: {en}");
            assert_eq!(catalog::chinese(en), Some(zh));
            owners.entry(zh).or_default().push(en);
        }
        for (zh, ens) in owners {
            if ens.len() == 1 {
                continue;
            }
            let case_mirrors = ens
                .iter()
                .all(|en| en.to_lowercase() == ens[0].to_lowercase());
            let shared = SHARED_TRANSLATIONS.iter().any(|(a, b)| {
                ens.len() == 2 && ((ens[0] == *a && ens[1] == *b) || (ens[0] == *b && ens[1] == *a))
            });
            assert!(
                case_mirrors || shared,
                "duplicate Chinese value: {zh} for {ens:?}"
            );
        }
    }
}
