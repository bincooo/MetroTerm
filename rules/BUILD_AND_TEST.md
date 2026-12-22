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
