# MetroTerm

MetroTerm（仓库目录 `termx`，crate 统一 `term-*` 前缀，可执行文件 `metroterm`）是一个 GPUI 桌面终端工作台。本术语表统一代码与文档中的名词，并显式区分容易混淆的概念，作为命名与讨论的唯一依据。

## Language

### 核心实体

**Workbench**：
应用外壳的根实体（`term-app/src/shell/mod.rs` 的 `Workbench`），组装左面板、dock 面板、终端区、状态栏与对话框，并持有 `TerminalTabEntry` 列表等全部 UI 状态。
_Avoid_: 用 “shell” 指该实体（口语可，但实体名一律 `Workbench`）

**Session**：
一个正在运行的终端连接实例，随标签打开而创建、随标签关闭而销毁。`term-session` 面板即“打开中的 session 列表”。它是运行时对象，保存在 `TerminalTabEntry.primary_view` 的 `session` 字段上。
_Avoid_: 用 “session” 指持久化的连接配置（那是 `ConnectionProfile`）

**ConnectionProfile**：
保存在 Explorer 连接树里的连接配置（`term-core/src/domain.rs` 的 `ConnectionProfile`）。持久化存在；重新打开它会创建一个新的 `Session`。
_Avoid_: session profile、profile、单独的 connection

**Folder**：
Explorer 连接树中的分组节点（`term-explorer` 的 `SessionFolder`），用于归类 `ConnectionProfile`。
_Avoid_: directory（directory 专指文件系统目录，属 `term-files`）

**Tunnel**：
绑定到 loopback 的 SSH 本地/动态端口转发（`term-core/src/tunnel/`）。crate 已由 `term-tunnels` 改名为 `term-tunnel`（统一为单数）。
_Avoid_: port forwarding（口语可，但概念名用 Tunnel）

### 面板与布局

**DockPanelView**：
可停靠面板的内容类型枚举（`term-panel-api` 的 `DockPanelView`：Explorer、Filer、Sender、Sessions、Monitor、Snippets、Tunnels）。其变体名是写入用户配置与 workspace 快照的持久化 wire id，改动必须带兼容层。
_Avoid_: 把 “view” 也用于指面板类型

**Panel**：
每个面板 crate（`term-explorer`/`term-files`/`term-session`/…）内部的渲染实体，统一命名为 `Panel`；`term-app` 中对应的适配器实现放在 `shell/<面板名>/` 下。
_Avoid_: 与 `DockPanelView` 混称

**Tab**（`TerminalTabEntry`）：
一个标签页，持有一个 `ConnectionProfile` 与一个 `primary_view`（`TerminalView`）；一个 Tab 托管一个 `Session`。分屏（`TerminalSplit`）的叶子引用若干 Tab id。
_Avoid_: 用 tab 指运行时连接本身（那是 Session）

### 输入与焦点

**Caret**：
文本输入框里的插入光标（闪烁的竖线）。只在输入框持有焦点时绘制。
_Avoid_: 用 cursor 指输入框插入点

**Cursor**：
终端区域里的光标，与输入框的 Caret 是不同概念；外观设置里的「Cursor blink」只针对它。
_Avoid_: 用 caret 指终端光标

### 已知命名债务（历史遗留，本次不改）

**Filer / Files**：
Files 面板目前有三套叫法并存——crate `term-files`、变体 `Filer`、显示标签 “Files”、类型前缀 `Filer*`/`Files*`/`File*`。本次暂不收敛；将来若统一，应在一次破坏性变更中收敛为 `File*`。
_Avoid_: 新代码再引入第四种叫法

**Explorer**：
`term-explorer` 实为“连接树 / 会话目录树”，不是文件浏览器（文件浏览器是 `term-files`）。名称保留，凡说 “Explorer” 均指连接树。
_Avoid_: 将 `term-explorer` 与文件浏览混为一谈

**draft**：
“会话草稿”概念分三层且均有合理归属：`term-core/draft.rs`（`SessionDraft` 纯校验）、`term-app/src/shell/draft_state.rs`（`DraftState` UI 状态）、`shell/dialog/connection/draft.rs`（Workbench 提交方法）。分层保留，不合并。
_Avoid_: 三处再各自演化出不同叫法
