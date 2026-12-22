# MetroTerm

MetroTerm 是一款基于 Rust 与 GPUI 开发的桌面终端工作台。它把本地终端、远程连接、文件管理、系统监视和批量命令集中在同一个窗口里，界面采用直角 Metro 风格，提供 Dark、Light、Gold 三套配色。

## 预览

<table>
  <tr>
    <td><img width="570" src="https://github.com/user-attachments/assets/b608f34d-2715-4f41-993a-c201e960078d" /></td>
    <td><img width="570" src="https://github.com/user-attachments/assets/213a67cd-80c1-4ce0-812c-8d1a735b4e27" /></td>
  </tr>
</table>

## 主要功能

- **多种连接方式**：本地 Shell（PTY）、SSH、Telnet（实验性）、原始 TCP 与串口。
- **标签与分屏**：终端标签可拖动排序，支持左右、上下分屏与窗格缩放；工作区可切换、重命名，并随窗口布局一起保存。
- **文件面板**：本地文件与 SFTP 远程文件共用同一界面，支持浏览、搜索、多选、复制、移动、权限修改及上传下载。
- **SSH 隧道**：图形化管理本地转发、远程转发与 SOCKS 动态代理。
- **系统监视**：查看本机或 SSH 远端的 CPU、内存、网络、磁盘与进程信息。
- **发送器**：把多行命令按行或按字符发送到当前、指定或全部会话。
- **Agent 状态提示**：识别常见命令行 Agent 的工作、等待输入与完成状态，并可提示音效。
- **终端增强**：查找、选区、回滚导出、超链接识别，以及 SIXEL、iTerm 与 Kitty 图形协议（部分）。
- **隐私保护**：应用内锁屏，支持密码与隐私遮罩。
- **主题与语言**：Dark、Light、Gold 三套主题，支持中文与英文界面。

## 运行环境

- **Rust**：2024 edition，需要 Rust 1.96 或更新版本（项目 `rust-toolchain.toml` 指定 stable 通道）。
- **操作系统**：当前主要在 Linux（X11）上验证。Wayland、macOS 与 Windows 的部分功能仍在验证中，具体见下方“平台状态”。
- **Linux 依赖**（Debian/Ubuntu 示例）：

  ```bash
  sudo apt install pkg-config libx11-dev libxcb1-dev libxkbcommon-dev \
    libxkbcommon-x11-dev libwayland-dev libfontconfig1-dev libfreetype-dev \
    libssl-dev libasound2-dev libvulkan-dev libdbus-1-dev
  ```

## 快速开始

从源码运行：

```bash
git clone -b feature/gpui https://github.com/bincooo/MetroTerm.git
cd MetroTerm
cargo run --package term-app --bin metroterm
```

构建发布版本：

```bash
cargo build --release --package term-app --bin metroterm
./target/release/metroterm
```

在 Debian/Ubuntu 上可生成安装包：

```bash
bash scripts/package-deb.sh
```

安装包输出到 `releases/` 目录。

## 常用快捷键

| 快捷键 | 功能 |
| :--- | :--- |
| `Ctrl+Shift+T` | 新建本地终端标签 |
| `Ctrl+Shift+N` | 新建连接 |
| `Ctrl+Shift+P` | 打开命令面板 |
| `Ctrl+Shift+1…9` | 切换到第 1–9 个工作区 |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | 复制 / 粘贴 |
| `Ctrl+F` | 在终端中搜索 |
| `Ctrl+B` 后按 `%` / `"` | 左右 / 上下分屏 |
| `Ctrl+Alt+M` | 显示或隐藏右侧面板 |
| `Ctrl+J` | 显示或隐藏底部发送器 |
| `Ctrl+Alt+T` | 切换主题（Dark → Light → Gold） |
| `Ctrl+Shift+F` | 专注模式 |
| `F11` | 终端全屏 |

完整快捷键列表见 [rules/FEATURES.md](rules/FEATURES.md)。

## 数据与配置

MetroTerm 把配置保存在 `~/.metroterm/` 目录中：

| 文件 | 内容 |
| :--- | :--- |
| `workspaces.json` | 工作区、布局、会话配置与窗口尺寸 |
| `lock.json` | 锁屏设置（密码以 PBKDF2-SHA256 摘要保存） |
| `log-settings.json` | 日志级别与轮转设置 |
| `mcp.json` | MCP 服务设置（令牌明文保存，仅当前用户可读写） |
| `logs/` | 应用日志与崩溃日志 |

配置文件中包含主机名、用户名和私钥路径等信息，分享前请先检查。密码的保存方式取决于具体对话框的选项，详见 [rules/FEATURES.md](rules/FEATURES.md)。

## 平台状态

| 平台 | 状态 |
| :--- | :--- |
| Linux（X11） | 主要验证平台，大部分功能已通过自动化与实机测试 |
| Linux（Wayland） | 基本可用，焦点、置顶与部分窗口行为仍待验证 |
| macOS / Windows | 部分代码为理论实现，尚未完成实机验收 |

## 安全与使用须知

- SOCKS 代理与本地转发默认只监听回环地址，但服务器策略可能改变这一行为，使用前请检查。
- 应用锁屏是应用内的隐私保护，不等同于操作系统锁屏，也不会加密本地文件。
- MCP 服务默认关闭，只监听 `127.0.0.1`，启用写工具后每个写操作仍需逐次确认。
- 导出的终端内容可能包含敏感信息，请勿直接在不可信环境中重放。

## 常见问题

### vim 提示 `E558: Terminal entry not found` / `'xterm-kitty' not known`

会话的终端类型设为 `xterm-kitty` 时，运行程序的机器必须有对应的 terminfo 条目。否则 vim 等程序会报此错误。

解决方法（在**运行 vim 的机器上**执行，远程服务器也要装）：

- Debian / Ubuntu：`sudo apt install kitty-terminfo`
- 从装有 kitty 的机器推送：`infocmp -x xterm-kitty | ssh <主机> -- tic -x -`

安装后请重新打开终端（或重新登录 SSH）再运行 vim，已打开的 shell 不会读取新条目。

如果不想安装，可以在 shell 中执行 `export TERM=xterm-256color`，或把会话的终端类型改回默认值（留空）。

## 文档

- [rules/FEATURES.md](rules/FEATURES.md)：功能细节、快捷键、测试场景与安全限制。
- [rules/ARCHITECTURE.md](rules/ARCHITECTURE.md)：工作台布局、Crate 分层与主题体系。
- [rules/BUILD_AND_TEST.md](rules/BUILD_AND_TEST.md)：构建环境、测试命令与打包流程。
- [rules/CODING.md](rules/CODING.md)、[rules/STYLED.md](rules/STYLED.md)：编码规范与样式约定。

## 许可证

本项目以 `Apache-2.0 OR MIT` 双许可证发布。第三方组件的归属信息见 `packaging/deb/copyright` 与 `packaging/deb/licenses/`。
