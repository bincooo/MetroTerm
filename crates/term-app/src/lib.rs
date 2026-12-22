//! MetroTerm 桌面应用库表面。
//!
//! 暴露 `shell` / `actions` / `single_instance` 供集成测试与外部测试装置复用，
//! 无需经过 `metroterm` 二进制入口。

pub mod actions;
pub mod shell;
#[cfg(unix)]
pub mod single_instance;

/// 应用与所有 GPUI 测试窗口共用的图标资源入口。
pub fn desktop_application() -> gpui::Application {
    gpui_platform::application().with_assets(term_ui::icons::IconAssets)
}
