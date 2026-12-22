//! 模态对话框与原生确认窗口的状态。
//!
//! 从 `Workbench` 中抽出，减少 `Workbench` 的字段数量。

use gpui::WindowHandle;

use super::dialogs;
use super::{ActiveModal, ActiveTextInput, MetroDialogWindow, WindowDialog};

/// 对话框状态。由 `Workbench` 持有。
pub(crate) struct DialogState {
    pub(crate) dialog_window: Option<(ActiveModal, WindowHandle<MetroDialogWindow>)>,
    pub(crate) suspended_dialogs: Vec<(
        ActiveModal,
        WindowHandle<MetroDialogWindow>,
        ActiveTextInput,
    )>,
    pub(crate) confirmation_window: Option<WindowHandle<dialogs::confirm::NativeCloseConfirmation>>,
    pub(crate) confirmation_saved_input: ActiveTextInput,
    pub(crate) window_dialog: Option<WindowDialog>,
    pub(crate) native_confirmation_open: bool,
    pub(crate) confirmation_generation: u64,
}

impl DialogState {
    pub(crate) fn new() -> Self {
        Self {
            dialog_window: None,
            suspended_dialogs: Vec::new(),
            confirmation_window: None,
            confirmation_saved_input: ActiveTextInput::None,
            window_dialog: None,
            native_confirmation_open: false,
            confirmation_generation: 0,
        }
    }
}
