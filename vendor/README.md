# vendor/

本目录保存 crates.io 发布版的本地副本，通过根 `Cargo.toml` 的 `[patch.crates-io]`
覆盖对应依赖。所有副本都从 crates.io 的发布包解出，只保留构建需要的
`Cargo.toml`、`src/` 和许可证文件（发布包里的 `Cargo.toml.orig`、`Cargo.lock`、
`tests/`、`examples/`、`benches/` 等已删除），并按下表打补丁。

每个副本相对上游发布包的实际改动都已导出为补丁文件，升级时套用即可：

| 目录 | 包名 | 版本 | 补丁文件 | 改动摘要 |
| --- | --- | --- | --- | --- |
| `alacritty_terminal/` | `alacritty_terminal` | 0.26.0 | `patches/alacritty_terminal-0.26.0.patch` | 主/备网格只读访问、DEC 47/1047/1049 语义、行级内联图片锚点等 |
| `icy-sixel/` | `icy_sixel` | 0.7.0 | `patches/icy_sixel-0.7.0.patch` | 终端输入尺寸/像素上限与解码限制 |
| `gpui-pre-linux/` | `gpui-pre-linux` | 0.3.14 | `patches/gpui-pre-linux-0.3.14.patch` | SHAPE 输入区域裁剪、窗口四角专用光标 |
| `gpui-pre-wgpu/` | `gpui-pre-wgpu` | 0.3.14 | `patches/gpui-pre-wgpu-0.3.14.patch` | 字体回退链按正体常规字面做覆盖检查 |

补丁以 `patch -p1` 套用；升级、冲突处理与重新生成补丁的步骤见
[`patches/README.md`](patches/README.md)。

## gpui-pre-linux

来源：crates.io `gpui-pre-linux` 0.3.14，发布包 `.crate` 的 SHA-256 为
`9515d52d8378c5dda95b3b2536d3d05ea2431bc25d1d8bb4cdeb32f21090f4a1`。

### 1. X11 SHAPE 输入区域裁剪

`src/linux/x11/window.rs` 为 `PlatformWindow` 实现了 `set_input_region`（使用
`xcb` 的 SHAPE 扩展），`Cargo.toml` 中 `x11rb` 相应打开 `shape` feature。应用通过
`Window::set_input_region` 把窗口输入区域限制到可见表面上，透明阴影留白因此不接收
鼠标事件，点击会穿透到下方窗口；可缩放的窗口则保留整个表面的输入区域，边缘留白
仍可拖拽缩放。

### 2. 窗口四角专用缩放光标

GPUI 的 `CursorStyle` 只有 `ResizeUpLeftDownRight`（NW/SE）和
`ResizeUpRightDownLeft`（NE/SW）两个对角样式，每个样式覆盖两个角。Linux 桌面
（Linux Mint 的 Bibata、Adwaita 等）为四个角提供了独立的角度图案光标
（`top_left_corner`、`top_right_corner`、`bottom_left_corner`、
`bottom_right_corner`），而原来的对角样式会先命中 `size_fdiag` 这类通用双箭头。

补丁在 `src/linux/x11/client.rs` 中记录指针在窗口内的位置（`pointer_location`，
由 XInput motion/enter 事件更新），并让 `src/linux/platform.rs` 的
`diagonal_resize_corner` 按指针所在的半区把对角样式解析成具体的角：
`corner_cursor_icon_names` 依次尝试 `*_corner`、`nw/ne/sw/se-resize`，最后回退到
原来的 `size_fdiag`/`size_bdiag` 双箭头名称，因此没有角光标的旧主题行为不变。
光标缓存也改为按“样式 + 角”缓存，避免同一个对角样式在两个角之间复用错误的图标。

Wayland 的 cursor-shape-v1 协议只有 `nwse-resize`/`nesw-resize` 标准形状，没有
四角形状，因此 Wayland 保持原行为；主题缺少 `*_corner` 名称时同样回退到双箭头。

## gpui-pre-wgpu

来源：crates.io `gpui-pre-wgpu` 0.3.14（`Cargo.lock` 记录的校验和
`2bbfee2ae183cf4bf5b1ee3a73f2b8fd726f0b78861b0c950308f6e9d0a33f2c`）。

### 字体回退链的覆盖检查字面

`src/cosmic_text_system.rs` 的 `load_family` 为每个回退字体家族建立链项时取
`fb_ids.first()`，随后 `pick_covering_slot` 只用这一个字面判断某码位是否被该家族覆盖。
字体数据库中同一家族的字面顺序并不固定，Linux 上系统 DejaVu Sans Mono 排在最前的
可能是斜体字面；斜体缺少 `❯` 等正体才有的字形，回退链就会跳过 DejaVu，让这些符号
落到后面自带图标字体的回退字体（如内嵌的 RobotoMono Nerd Font Mono）上，按后者
更大的字形绘制，表现为 `/plugins` 等界面里的箭头偏大。

补丁改为在家族的字面中优先选择非斜体、字重最接近常规（400）的字面作为链项，与普通
文本运行实际使用的字面一致；渲染时的字重/样式仍由 `Attrs` 按主字体决定。
