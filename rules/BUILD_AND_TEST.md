# MetroTerm 构建、测试与打包

> 本文件记录环境依赖、常用命令、测试脚本与打包流程，供开发者与维护者参考。

> **注意（当前 `feature/gpui` 分支）**：本检出不包含 `docs/`（预览图）、`scripts/tests/`（GUI/集成测试脚本）、`.cargo/config.toml` 与 `Justfile`，因此下文引用的这些脚本和别名需在完整仓库中才能运行。Debian 打包脚本实际位于 `scripts/package-deb.sh`（不是 `scripts/build/`）。

## 4. 构建、测试与运行指南 (Quick Start)

### 环境依赖
- **Rust**：清单声明最低 `1.96`（`edition = "2024"`）；最低版本兼容性尚未验证。
- **Linux 系统开发包**：`libxcb1-dev`, `libxkbcommon-dev`, `libxkbcommon-x11-dev`, `libwayland-dev`, `libfontconfig1-dev`, `libfreetype-dev`, `libdbus-1-dev`, `libssl-dev`, `libasound2-dev`, `libvulkan-dev`。

### 常用工程命令

```bash
# 1. 全工作区类型检查
cargo check --workspace --all-targets

# 2. 运行全部单元测试（含真实 PTY + alacritty_terminal 回环测试与四分区几何断言）
cargo test --workspace

# 3. 严格 Clippy 静态检查（零警告门禁）
cargo clippy --workspace --all-targets -- -D warnings

# 4. 启动原生 GPUI 桌面窗口（纯 GUI，无命令行参数）
cargo run -p term-app --bin metroterm
```

---


### Debian 打包

运行 `bash scripts/package-deb.sh`，生成的 `.deb` 和 `.deb.sha256` 写入 `releases/`；在该目录运行 `sha256sum -c metroterm_0.0.1_amd64.deb.sha256` 校验。包名为 `metroterm`，安装时会自动替换原版的 `metro-term` 和旧包 `metroterm-gpui`。脚本使用 `dpkg-shlibdeps` 按构建主机解析动态库的最低版本，并补充运行时动态加载的图形库；因此安装包需要满足构建主机所要求的库版本，并非对所有 Debian/Ubuntu 版本通用。构建缓存与打包临时目录不属于发布产物。


系统凭据集成测试使用 `bash scripts/tests/test-keyring-integration.sh`，需要 `dbus-run-session`、`gdbus`、`gnome-keyring-daemon` 以及 SSH 集成测试依赖；它创建独立临时 HOME、会话总线和测试密钥环，不访问真实桌面凭据。也可通过 `GNOME_KEYRING_DAEMON` 指定测试守护进程路径。该测试验证存储、读取、删除、未找到、错误密码不存储及指纹隔离；无 D-Bus 服务的失败行为另以 `METROTERM_CRED_TEST=unavailable bash scripts/tests/test-ssh-integration.sh` 验证。Linux X11 另验证实际界面保存、使用和删除；Windows/macOS 原生凭据库尚未实机验证。

SSH 后端的可选集成测试使用 `bash scripts/tests/test-ssh-integration.sh`，需要本机 `sshd`、`ssh-keygen`、`ssh-agent` 和 `ssh-add`；脚本仅在临时目录创建测试密钥并绑定回环地址，不修改系统 SSH 配置。它验证底层及桌面会话工作线程，但不自动验证 GUI 或凭据存储；Linux X11 桌面主机确认、agent、密码重试、加密私钥与两轮 OTP 另做手工集成验证。

Agent 自动化可运行 `bash scripts/tests/test-agent-gui.sh`、`bash scripts/tests/test-agent-session-panel-gui.sh`、`bash scripts/tests/test-agent-status-icons-gui.sh`、`bash scripts/tests/test-agent-wait-audio-gui.sh` 和 `bash scripts/tests/test-agent-audio.sh` 和 `bash scripts/tests/test-agent-sound-select-gui.sh`；其中会话面板测试通过模拟 Agent 在三套主题下验证单行/双行切换、状态变化和第二行点击；状态图标测试覆盖空闲、工作、需要输入、后台完成及恢复空闲；等待提醒测试通过真实 PTY、X11 和 ALSA 文件输出验证提醒、去重与关闭开关；音频测试使用 ALSA null 输出，这些测试只验证音频管线不证明能听到声音。

