//! 会话草稿的领域校验。
//!
//! 这里只做**纯校验**，不依赖任何 UI 类型：把 `SessionDraft` 交给 [`validate`]，
//! 返回结构化的 [`DraftError`]。应用层（`term-app`）负责把错误文案展示到界面。
//!
//! 校验项从原 `shell/dialog/connection/draft.rs::submit_new_session_draft` 的内联分支下沉而来，
//! 目的是让核心规则可以脱离 GPUI 单元测试。

use crate::serial::SerialSettings;
use crate::{ProxySpec, TransportKind};

/// 提交会话草稿时需要校验的全部字段。均为纯数据，便于构造测试。
#[derive(Clone, Debug)]
pub struct SessionDraft {
    pub name: String,
    pub transport: TransportKind,
    pub host: String,
    pub user: String,
    pub port: u16,
    pub term: String,
    pub identity_file: String,
    pub serial: SerialSettings,
    /// 代理种类。`None` 表示不使用自定义代理（可能是全局代理或直连）。
    pub proxy: ProxySpec,
    /// 是否使用自定义代理（SOCKS5 / HTTP CONNECT）。
    /// `false` 时忽略 `proxy` 内容（对应原 UI 的 `ProxyKind::None/Global/JumpHost`）。
    pub custom_proxy: bool,
    pub proxy_username: String,
    /// 跳板机链路；仅在 `transport == Ssh` 且使用跳板模式时由调用方填充。
    pub ssh_jumps: Vec<crate::SshJump>,
    /// 是否处于跳板模式（对应原 UI 的 `ProxyKind::JumpHost`）。
    pub use_jump_host: bool,
    /// 正在编辑「默认会话」模板（允许主机/用户留空）。
    pub editing_defaults: bool,
    pub default_ssh_port: u16,
    pub default_shell: String,
}

/// 结构化的草稿校验错误。应用层据此选择展示文案或本地化。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DraftError {
    EmptyName,
    SshHostRequired,
    SshUserRequired,
    HostRequired,
    PortZero,
    SerialDeviceRequired,
    BaudOutOfRange,
    ProxyPortZero,
    ProxyHostEmpty,
    ProxySettings(String),
    HostControlChars,
    HostWhitespace,
    UserControlChars,
    TermControlChars,
    IdentityPathControlChars,
    DefaultPortOrShellInvalid,
    JumpRoute(String),
}

impl std::fmt::Display for DraftError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName => f.write_str("Session name cannot be empty"),
            Self::SshHostRequired => f.write_str("Invalid session: SSH host is required"),
            Self::SshUserRequired => f.write_str("Invalid session: SSH username is required"),
            Self::HostRequired => f.write_str("Invalid session: host is required"),
            Self::PortZero => f.write_str("Invalid session: port must be nonzero"),
            Self::SerialDeviceRequired => f.write_str("Invalid session: serial device is required"),
            Self::BaudOutOfRange => f.write_str("Invalid session: baud rate must be 1 to 4000000"),
            Self::ProxyPortZero => f.write_str("Invalid session: proxy port must be nonzero"),
            Self::ProxyHostEmpty => f.write_str("Proxy host cannot be empty"),
            Self::ProxySettings(detail) => write!(f, "Invalid session: {detail}"),
            Self::HostControlChars => {
                f.write_str("Invalid session: host or device contains control characters")
            }
            Self::HostWhitespace => f.write_str("Invalid session: host contains whitespace"),
            Self::UserControlChars => {
                f.write_str("Invalid session: username contains control characters")
            }
            Self::TermControlChars => {
                f.write_str("Invalid session: TERM contains control characters")
            }
            Self::IdentityPathControlChars => {
                f.write_str("Invalid session: private key path contains control characters")
            }
            Self::DefaultPortOrShellInvalid => {
                f.write_str("Invalid session: default SSH port or shell is invalid")
            }
            Self::JumpRoute(detail) => f.write_str(detail),
        }
    }
}

impl std::error::Error for DraftError {}

impl SessionDraft {
    fn is_remote(&self) -> bool {
        matches!(
            self.transport,
            TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp
        )
    }
}

/// 校验一份会话草稿。返回首个不满足的规则。
///
/// 顺序与原 UI 内联校验保持一致，确保错误提示的可预期性。
pub fn validate(draft: &SessionDraft) -> Result<(), DraftError> {
    // 1. 名称
    if draft.name.trim().is_empty() {
        return Err(DraftError::EmptyName);
    }

    // 2-7. 各传输类型的必填字段与取值
    match draft.transport {
        TransportKind::Ssh if !draft.editing_defaults && draft.host.trim().is_empty() => {
            return Err(DraftError::SshHostRequired);
        }
        TransportKind::Ssh if !draft.editing_defaults && draft.user.trim().is_empty() => {
            return Err(DraftError::SshUserRequired);
        }
        TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp
            if !draft.editing_defaults && draft.host.trim().is_empty() =>
        {
            return Err(DraftError::HostRequired);
        }
        TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp if draft.port == 0 => {
            return Err(DraftError::PortZero);
        }
        TransportKind::Serial if !draft.editing_defaults && draft.host.trim().is_empty() => {
            return Err(DraftError::SerialDeviceRequired);
        }
        TransportKind::Serial
            if draft.serial.baud_rate == 0 || draft.serial.baud_rate > 4_000_000 =>
        {
            return Err(DraftError::BaudOutOfRange);
        }
        _ => {}
    }

    // 8-10. 代理：仅远程传输且启用自定义代理时才校验
    // （本地/串口即使 UI 上残留代理选项，也按原行为忽略，不下发校验）。
    if draft.is_remote() && draft.custom_proxy {
        if let ProxySpec::Socks5 { host, port } | ProxySpec::HttpConnect { host, port } =
            &draft.proxy
        {
            if *port == 0 {
                return Err(DraftError::ProxyPortZero);
            }
            if host.trim().is_empty() {
                return Err(DraftError::ProxyHostEmpty);
            }
        }
        let user = draft.proxy_username.trim();
        let user = (!user.is_empty()).then_some(user);
        if let Err(error) = crate::proxy::validate_settings(&draft.proxy, user) {
            return Err(DraftError::ProxySettings(error.to_string()));
        }
    }

    // 11. 主机/设备控制字符
    if draft.transport != TransportKind::Local && draft.host.chars().any(char::is_control) {
        return Err(DraftError::HostControlChars);
    }
    // 12. 远程主机空白
    if draft.is_remote() && draft.host.trim().chars().any(char::is_whitespace) {
        return Err(DraftError::HostWhitespace);
    }
    // 13. 用户名控制字符
    if draft.transport != TransportKind::Local && draft.user.chars().any(char::is_control) {
        return Err(DraftError::UserControlChars);
    }
    // 14. TERM 控制字符
    if draft.term.chars().any(char::is_control) {
        return Err(DraftError::TermControlChars);
    }
    // 15. 私钥路径控制字符
    if (draft.transport == TransportKind::Ssh || draft.editing_defaults)
        && draft.identity_file.chars().any(char::is_control)
    {
        return Err(DraftError::IdentityPathControlChars);
    }
    // 16. 默认 SSH 端口 / shell
    if draft.editing_defaults
        && (draft.default_ssh_port == 0 || draft.default_shell.chars().any(char::is_control))
    {
        return Err(DraftError::DefaultPortOrShellInvalid);
    }
    // 17. 跳板链路（仅跳板模式下校验）
    if draft.transport == TransportKind::Ssh && draft.use_jump_host {
        if let Err(error) = crate::ssh_jump::validate(&draft.ssh_jumps, &draft.host, draft.port) {
            return Err(DraftError::JumpRoute(format!(
                "Invalid SSH jump route: {error}"
            )));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> SessionDraft {
        SessionDraft {
            name: "demo".into(),
            transport: TransportKind::Ssh,
            host: "example.com".into(),
            user: "root".into(),
            port: 22,
            term: "xterm-256color".into(),
            identity_file: String::new(),
            serial: SerialSettings::default(),
            proxy: ProxySpec::None,
            custom_proxy: false,
            proxy_username: String::new(),
            ssh_jumps: Vec::new(),
            use_jump_host: false,
            editing_defaults: false,
            default_ssh_port: 22,
            default_shell: "/bin/bash".into(),
        }
    }

    #[test]
    fn valid_ssh_draft_passes() {
        assert_eq!(validate(&base()), Ok(()));
    }

    #[test]
    fn empty_name_rejected() {
        let mut d = base();
        d.name = "   ".into();
        assert_eq!(validate(&d), Err(DraftError::EmptyName));
    }

    #[test]
    fn ssh_host_and_user_required() {
        let mut d = base();
        d.host.clear();
        assert_eq!(validate(&d), Err(DraftError::SshHostRequired));
        let mut d = base();
        d.user.clear();
        assert_eq!(validate(&d), Err(DraftError::SshUserRequired));
    }

    #[test]
    fn editing_defaults_allows_empty_host() {
        let mut d = base();
        d.editing_defaults = true;
        d.host.clear();
        d.user.clear();
        assert_eq!(validate(&d), Ok(()));
    }

    #[test]
    fn port_zero_rejected() {
        let mut d = base();
        d.port = 0;
        assert_eq!(validate(&d), Err(DraftError::PortZero));
    }

    #[test]
    fn serial_baud_range() {
        let mut d = base();
        d.transport = TransportKind::Serial;
        d.serial.baud_rate = 0;
        assert_eq!(validate(&d), Err(DraftError::BaudOutOfRange));
        d.serial.baud_rate = 4_000_001;
        assert_eq!(validate(&d), Err(DraftError::BaudOutOfRange));
        d.serial.baud_rate = 115_200;
        assert_eq!(validate(&d), Ok(()));
    }

    #[test]
    fn custom_proxy_requires_host_and_port() {
        let mut d = base();
        d.custom_proxy = true;
        d.proxy = ProxySpec::Socks5 {
            host: " ".into(),
            port: 1080,
        };
        assert_eq!(validate(&d), Err(DraftError::ProxyHostEmpty));

        let mut d = base();
        d.custom_proxy = true;
        d.proxy = ProxySpec::Socks5 {
            host: "proxy".into(),
            port: 0,
        };
        assert_eq!(validate(&d), Err(DraftError::ProxyPortZero));
    }

    #[test]
    fn control_chars_rejected() {
        let mut d = base();
        d.host = "host\u{7}".into();
        assert_eq!(validate(&d), Err(DraftError::HostControlChars));

        let mut d = base();
        d.term = "xterm\u{1}".into();
        assert_eq!(validate(&d), Err(DraftError::TermControlChars));

        let mut d = base();
        d.user = "user\u{2}".into();
        assert_eq!(validate(&d), Err(DraftError::UserControlChars));
    }

    #[test]
    fn host_whitespace_rejected_for_remote() {
        let mut d = base();
        d.host = "exa mple.com".into();
        assert_eq!(validate(&d), Err(DraftError::HostWhitespace));
    }

    #[test]
    fn identity_path_checked_for_ssh() {
        let mut d = base();
        d.identity_file = "key\u{3}".into();
        assert_eq!(validate(&d), Err(DraftError::IdentityPathControlChars));
    }

    #[test]
    fn default_port_or_shell_checked_when_editing_defaults() {
        let mut d = base();
        d.editing_defaults = true;
        d.default_ssh_port = 0;
        assert_eq!(validate(&d), Err(DraftError::DefaultPortOrShellInvalid));
    }

    #[test]
    fn local_transport_ignores_proxy_settings() {
        // 本地传输即使残留了代理选项，也不应触发代理校验（与原 UI 行为一致）。
        let mut d = base();
        d.transport = TransportKind::Local;
        d.custom_proxy = true;
        d.proxy = ProxySpec::Socks5 {
            host: String::new(),
            port: 0,
        };
        assert_eq!(validate(&d), Ok(()));
    }

    #[test]
    fn jump_route_only_checked_in_jump_mode() {
        let mut d = base();
        d.ssh_jumps = vec![crate::SshJump {
            host: "jump".into(),
            port: 22,
            username: "u".into(),
            auth: crate::SshAuthPreference::Auto,
            identity_file: None,
            remember_password: false,
            from_profile: false,
        }];
        // 未开启跳板模式：不校验
        assert_eq!(validate(&d), Ok(()));
        // 开启后：与目标重复应被拒绝
        d.use_jump_host = true;
        d.ssh_jumps[0].host = "example.com".into();
        d.ssh_jumps[0].port = 22;
        assert!(matches!(validate(&d), Err(DraftError::JumpRoute(_))));
    }
}
