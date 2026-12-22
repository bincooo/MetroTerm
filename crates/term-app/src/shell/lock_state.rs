//! 锁屏界面状态：锁屏视图、错误提示与密码输入字段。
//!
//! 从 `Workbench` 中抽出，减少 `Workbench` 的字段数量。

use super::LockView;

/// 锁屏界面状态。由 `Workbench` 持有。
pub(crate) struct LockState {
    pub(crate) lock_settings: term_lock::LockSettings,
    pub(crate) idle_lock_supported: bool,
    pub(crate) lock_view: Option<LockView>,
    pub(crate) lock_error: String,
    pub(crate) lock_broken: bool,
    pub(crate) lock_password: String,
    pub(crate) lock_confirm: String,
    pub(crate) lock_current: String,
    pub(crate) lock_field_visible: [bool; 3],
    pub(crate) lock_skip_prompt: bool,
}

impl LockState {
    pub(crate) fn new() -> Self {
        Self {
            lock_settings: term_lock::LockSettings::default(),
            idle_lock_supported: false,
            lock_view: None,
            lock_error: String::new(),
            lock_broken: false,
            lock_password: String::new(),
            lock_confirm: String::new(),
            lock_current: String::new(),
            lock_field_visible: [false; 3],
            lock_skip_prompt: false,
        }
    }
}
