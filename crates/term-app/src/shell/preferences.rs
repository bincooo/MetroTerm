//! 偏好设置子状态：界面/终端外观、字体、声音与语言等设置项。
//!
//! 从 `Workbench` 中抽出，`Workbench` 通过 `Deref`/`DerefMut` 转发，
//! 现有 `self.ui_font` 之类的字段访问写法保持不变。

use term_i18n::Language;
use term_theme::TerminalScheme;

/// 偏好设置状态。由 `Workbench` 持有；持久化见 `lifecycle::persist_workspaces`。
pub struct PreferencesState {
    pub font_ligatures: bool,
    pub(crate) ui_font: Option<String>,
    pub(crate) ui_font_size: u32,
    pub(crate) terminal_font: Option<String>,
    pub(crate) terminal_scheme_path: Option<String>,
    pub(crate) terminal_scheme_custom: Option<TerminalScheme>,
    pub(crate) bold_text: bool,
    pub(crate) cursor_blink: bool,
    pub(crate) cursor_style: u8,
    pub(crate) scrollback_lines: u32,
    pub(crate) background_opacity: u8,
    pub(crate) window_opacity: u8,
    pub(crate) window_opacity_supported: bool,
    pub(crate) applied_window_opacity: Option<u8>,
    pub(crate) agent_sound: crate::shell::agent::AgentSound,
    pub(crate) agent_sound_choice: crate::shell::agent::AgentSound,
    pub(crate) language: Language,
    pub(crate) native_titlebar: bool,
}

impl PreferencesState {
    /// 与 `Workbench::new` 中的默认值一致。
    pub(crate) fn new(font_ligatures: bool) -> Self {
        Self {
            font_ligatures,
            ui_font: None,
            ui_font_size: 13,
            terminal_font: None,
            terminal_scheme_path: None,
            terminal_scheme_custom: None,
            bold_text: true,
            cursor_blink: true,
            cursor_style: 0,
            scrollback_lines: term_core::TerminalSessionHandle::DEFAULT_SCROLLBACK_LINES as u32,
            background_opacity: 100,
            window_opacity: 100,
            window_opacity_supported: false,
            applied_window_opacity: None,
            agent_sound: crate::shell::agent::AgentSound::default(),
            agent_sound_choice: crate::shell::agent::AgentSound::default(),
            language: Language::English,
            native_titlebar: false,
        }
    }
}
