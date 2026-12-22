//! 代理设置状态：会话草稿中的代理字段、全局代理与代理测试凭据。
//!
//! 从 `Workbench` 中抽出，减少 `Workbench` 的字段数量。

use zeroize::Zeroizing;

use term_core::ProxySpec;

use super::ProxyKind;

/// 代理相关状态。由 `Workbench` 持有。
pub(crate) struct ProxyState {
    pub(crate) draft_proxy_kind: ProxyKind,
    pub(crate) draft_proxy_host: String,
    pub(crate) draft_proxy_username: String,
    pub(crate) proxy_test_password: Zeroizing<String>,
    pub(crate) global_proxy_test_target: String,
    pub(crate) draft_proxy_remember_password: bool,
    pub(crate) draft_session_proxy_credential_id: Option<String>,
    pub(crate) session_proxy_save_seq: u64,
    pub(crate) draft_proxy_port: u16,
    pub(crate) global_proxy: ProxySpec,
    pub(crate) global_proxy_username: Option<String>,
    pub(crate) global_proxy_credential_id: Option<String>,
    pub(crate) global_proxy_save_seq: u64,
    pub(crate) global_proxy_saving: bool,
}

impl ProxyState {
    pub(crate) fn new() -> Self {
        Self {
            draft_proxy_kind: ProxyKind::None,
            draft_proxy_host: String::new(),
            draft_proxy_username: String::new(),
            proxy_test_password: Zeroizing::new(String::new()),
            global_proxy_test_target: "www.gstatic.com/generate_204".into(),
            draft_proxy_remember_password: false,
            draft_session_proxy_credential_id: None,
            session_proxy_save_seq: 0,
            draft_proxy_port: 1080,
            global_proxy: ProxySpec::None,
            global_proxy_username: None,
            global_proxy_credential_id: None,
            global_proxy_save_seq: 0,
            global_proxy_saving: false,
        }
    }
}
