//! 新建/编辑会话草稿状态：连接表单字段、SSH 跳板与默认模板。
//!
//! 从 `Workbench` 中抽出，减少 `Workbench` 的字段数量。

use zeroize::Zeroizing;

use term_core::serial::SerialSettings;
use term_core::{ConnectionProfile, SshAuthPreference, TransportKind};

/// 会话草稿状态。由 `Workbench` 持有。
pub(crate) struct DraftState {
    pub(crate) draft_session_name: String,
    pub(crate) draft_session_host: String,
    /// Terminal type for the session's `TERM` variable; empty uses the default.
    pub(crate) draft_session_term: String,
    pub(crate) draft_session_user: String,
    /// Jump hosts for the session being edited, in connection order.
    pub(crate) draft_ssh_jumps: Vec<term_core::SshJump>,
    /// Index of the hop being edited in the custom jump-host dialog.
    pub(crate) editing_jump_index: Option<usize>,
    pub(crate) draft_identity_file: String,
    pub(crate) draft_ssh_password: Zeroizing<String>,
    pub(crate) draft_ssh_remember_password: bool,
    pub(crate) draft_jump_passwords: Vec<term_core::SshJumpPassword>,
    pub(crate) jump_user: String,
    pub(crate) jump_host: String,
    pub(crate) jump_port: String,
    pub(crate) jump_auth: SshAuthPreference,
    pub(crate) jump_identity_file: String,
    pub(crate) jump_password: Zeroizing<String>,
    pub(crate) jump_remember_password: bool,
    pub(crate) draft_default_shell: String,
    pub(crate) draft_default_ssh_port: u16,
    pub(crate) draft_session_port: u16,
    pub(crate) draft_local_echo: bool,
    pub(crate) draft_sftp_enabled: bool,
    pub(crate) draft_serial: SerialSettings,
    pub(crate) draft_ssh_auth: SshAuthPreference,
    pub(crate) draft_transport: TransportKind,
    pub(crate) draft_parent_folder: Option<String>,
    pub(crate) editing_profile_id: Option<String>,
    pub(crate) saving_as_profile: Option<ConnectionProfile>,
    pub(crate) editing_defaults: bool,
}

impl DraftState {
    pub(crate) fn new() -> Self {
        Self {
            draft_session_name: String::new(),
            draft_session_host: String::new(),
            draft_session_term: String::new(),
            draft_session_user: std::env::var("USER").unwrap_or_default(),
            draft_ssh_jumps: Vec::new(),
            editing_jump_index: None,
            draft_identity_file: String::new(),
            draft_ssh_password: Zeroizing::new(String::new()),
            draft_ssh_remember_password: false,
            draft_jump_passwords: Vec::new(),
            jump_user: std::env::var("USER").unwrap_or_default(),
            jump_host: String::new(),
            jump_port: "22".into(),
            jump_auth: SshAuthPreference::Auto,
            jump_identity_file: String::new(),
            jump_password: Zeroizing::new(String::new()),
            jump_remember_password: false,
            draft_default_shell: String::new(),
            draft_default_ssh_port: 22,
            draft_session_port: 22,
            draft_local_echo: false,
            draft_sftp_enabled: true,
            draft_serial: SerialSettings::default(),
            draft_ssh_auth: SshAuthPreference::Auto,
            draft_transport: TransportKind::Ssh,
            draft_parent_folder: None,
            editing_profile_id: None,
            saving_as_profile: None,
            editing_defaults: false,
        }
    }
}
