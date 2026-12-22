# MetroTerm 架构、布局与主题

> 本文件描述工程分层、工作台布局与配色体系，供开发者参考。

## 1. 核心架构与布局拓扑 (Workbench Topology)

严格实现指定的 **四工作区 + 顶部标题菜单栏 + 底部全宽状态栏** 几何约束，所有 `Z = 0` 平面组件遵循 `border-radius: 0px` 锐利直角与 `1px` 实线分割规范：

```text
+--------------------------------------------------+
| WindowChrome (30px) + MenuBar (28px, 全宽)        |
+----------+---------------------------+-----------+
|  left    |     terminal panel        |   right   |
|  panel   |  (alacritty + GPUI    |   panel   |
| (340px,  |   Element GPU Canvas,     |  (280px,  |
|  全高:    |   Tab 栏 + 工具栏 + 行号栏) |  Monitor/ |
| Explorer +---------------------------+  Snippets/|
| + Filer) |   footer panel（发送器，跨 中列+右列）   |
+----------+---------------------------------------+
| 状态栏 StatusBar (26px, 全宽)                     |
+--------------------------------------------------+
```

| 区域 | 默认尺寸 / 最小约束 | 核心职责与所属 Crate |
| :--- | :--- | :--- |
| **Left Panel** | 默认宽 `340px`（`min 180px`），主工作区**全高** | 上部 `Explorer` 会话目录树（支持折叠计数、过滤、快速新建 Local/SSH/Telnet/Serial）+ 下部 `Filer` 本地与 SFTP 文件浏览器（标签始终显示 `Files` / `文件`，不附加本机或状态；不可用说明显示在面板内容中；`term-explorer`, `term-files`） |
| **Terminal Panel** | 中列自适应 (`flex-1`) | `27px` 标签栏 + `39px` 面包屑工具栏 + `48px` 行号/时间戳 Gutter + 自定义 `gpui::Element` GPU 终端画布 + `Ctrl+F` 保留回滚增量搜索（`term-vt`, `term-terminal`） |
| **Right Panel** | 默认宽 `280px`（`min 180px`） | `Monitor`（Linux 本机及 SSH Linux 采样；macOS/Windows 本机及 SSH macOS 采样为跨平台理论实现，支持搜索、排序和暂停；安全信号操作目前仅 Linux）、`Snippets` 快捷命令库、`Tunnels` SSH 端口转发状态及启停（`term-monitor`, `term-tunnels`, `term-workspace`） |
| **Footer Panel (`发送器`)** | 默认高 `152px`（`min 90px`），**横跨中列 + 右列** | 多行带行号批量命令编辑器，支持按行 (`Line + \r`) / 按字符 (`Char`, `≥50ms`) 粒度、循环次数、发送间隔（`Line` 最小 `1.00s`，`Char` 最小 `50ms`），以及投递到 **当前会话 / 指定会话 / 全部会话**（`term-sender`） |
| **Status Bar (`状态栏`)** | 高 `26px`，**窗口全宽** | 在线状态指示、多工作区窗口槽位、实时光标行列与网格尺寸 (`Cols×Rows`)、`UTF-8`、`Local/Remote` 按键路由、锁定开关、`Dark / Light / Gold` 实时主题切换 |

Monitor 远端通过当前 SSH 连接执行固定的 `sh` 脚本：Linux 需要 `/proc`、`ps`、`df`、`getconf`；macOS 需要 `sysctl`、`vm_stat`、`netstat`、`ps`、`df` 等工具。输出限制 2 MiB，操作超时 12 秒，非 UTF-8 或超限结果拒绝。采样按连接代次和活动标签隔离，隐藏面板、暂停或平台报告窗口不可见时取消在途请求；不同窗口系统的遮挡可见性报告能力不同。仅列出前 20 条匹配进程，计数只包括可读取身份的进程。远端复制命令及发送信号需要 Python 3 的 `os.pidfd_open` 和 `signal.pidfd_send_signal`、Linux 内核 pidfd 支持及权限；不可用时拒绝，不退回不安全的 PID 信号。进程身份使用 PID 与 Linux 启动时钟 tick，极短时间内 PID 复用且启动 tick 相同仍不能区分；信号确认后断线或切换可能导致结果未知，已发送的信号无法撤回。远端采样实际间隔含采样耗时，关闭 SSH 通道不保证远端异常命令立即退出；路径含空白的挂载点和非 UTF-8 进程名可能无法正确显示。macOS/Windows 本地采样基于 sysinfo，SSH macOS CPU 总量按进程 CPU 近似估算、无每核及磁盘 I/O；不可安全绑定身份的 macOS/Windows 本地及 SSH macOS 进程信号与命令复制已禁用，可复制 PID/名称。上述非 Linux 功能仅交叉编译和模拟数据测试，未实机验证；其他远端系统暂不支持。

Agent 状态检测采用固定上游的规则与清单，显示在打开的会话列表：检测到 Agent 时，该 Shell 条目展开第二行，显示 Agent 名称及状态；工作中星形图标参考上游：以连接状态色高亮，每 1.4 秒旋转四分之一圈并缩放、停顿，小星在后半周期闪现，Agent 名称同时显示文字流光（`term-ui` 的 `shimmer_text`，仅工作中出现）；需要输入显示红色提示框并偶尔轻晃，完成显示绿色勾号并短暂描出，空闲或未知显示静止星形（GPUI 的减少动态效果标志开启时动画保持静止；目前尚未接入系统设置）；退出后恢复单行。条目仍可整体点击、拖动和显示会话信息；本地 Unix 尝试识别 PTY 前台进程，其他场景按可见屏幕/OSC 特征识别。工作、需要输入、已完成、空闲和未知属于启发式结果，CLI 版本变化或类似文本可能误报/漏报。每个会话只在内存保留有界可见屏幕与最多 256 字符的 OSC 信息，不保存原始输出历史或在日志中记录终端内容；这些内存仍可能包含敏感信息。断线或重连丢弃旧状态，未查看时完成显示 Done，重新查看后清除。Agent 进入需要输入时提醒一次（首次识别即等待也提醒），持续等待不会重复；用户向已识别 Agent 发送回车后，从工作转为空闲/完成也触发提醒。两种提醒共用设置的声音及关闭开关，多个提示会合并并以 1.5 秒限流，设置中通过开关启用提示音，开启后可在下拉菜单选择六种声音并使用相邻按钮试听；选择在保存后生效，取消不会应用。Linux 通过 ALSA 输出；无音频设备时试听会提示错误。Linux 真实 PTY/X11 自动化与 ALSA null 设备验证了主要流程，但没有对物理扬声器、人工作业或非 Linux 实机验证；后台音频受系统音频服务和设备可用性影响，无法保证用户听到。规则和提示音取自上游 Apache-2.0 项目，归属见 `crates/term-agent/README.md` 和打包版权文件。

---

## 2. Rust Workspace 工程化分层（20 个 Crate）

参考 `OxideTerm` 的 **纯领域层 (UI-free Domain Crates) 与 GPUI 视图层解耦** 原则组织为 20 个子 Crate；六个停靠面板（Explorer、Files、Sender、Session、Monitor、Tunnels）各自拥有独立的面板 crate，面板契约、宿主接口与被拒绝方案见 [`docs/adr/202612221200-panel-crates.md`](../docs/adr/202612221200-panel-crates.md)：

```text
metroterm/
├── Cargo.toml                         # Workspace 根配置 (Rust 2024, resolver = "2", 统一依赖版本与 Lints)
├── rust-toolchain.toml                # Rust 工具链与 rustfmt / clippy 组件声明
├── .cargo/config.toml                 # Cargo 快捷别名 (cargo app / check-all / test-core / lint)
├── Makefile                           # 标准化开发任务入口
├── deny.toml                          # cargo-deny 许可证与依赖合规审计策略
├── rules/CODING.md                    # 项目开发规则与用户明确约束
├── .github/workflows/ci.yml           # Ubuntu / macOS / Windows 多平台 CI 流水线
├── docs/
│   ├── ARCHITECTURE.md                # alacritty_terminal 线程模型与 GPUI 渲染管线文档
│   ├── DESIGN_TOKENS.md               # Metro 0px 设计规范与 Dark/Light/Gold 色板字典
│   ├── adr/                           # 架构决策记录（面板 crate 架构等）
│   └── previews/                      # 三套主题的矢量预览图（随仓库提供）
└── crates/
    ├── term-theme/                    # Metro 尺寸、主题语义 token 和终端色板（不依赖 GPUI）
    ├── term-i18n/                     # 英文 key → 中文的翻译目录、旧文案迁移桥及语言回退
    ├── term-ui/                       # 通用 GPUI 表单、按钮、图标、提示、过滤栏/下拉/滚轮组件与可组合对话框框架
    ├── term-vt/                       # alacritty_terminal 适配层：终端网格、快照、输入编码、选区与搜索
    ├── term-core/                     # 共享会话领域：连接配置、终端会话、SSH/SFTP/transport/tunnel 运行时与 portable-pty
    ├── term-panel-api/                # 无 GPUI 面板契约 crate：PanelState、DockPanelView
    ├── term-explorer/                 # Explorer 面板 crate：连接树模型、状态、视图与 Host
    ├── term-files/                    # Files 面板 crate：文件领域、本地/远程文件操作、传输队列、视图与 Host
    ├── term-sender/                   # Sender 面板 crate：发送调度器、状态、视图与 Host
    ├── term-session/                  # Session 面板 crate：会话列表状态、视图与 Host
    ├── term-monitor/                  # Monitor 面板 crate：主机遥测/远程监控采样、进程操作、视图与 Host
    ├── term-tunnels/                  # Tunnels 面板 crate：隧道配置模型、运行状态、视图与 Host
    ├── term-lock/                     # 应用锁配置、PBKDF2 密码校验与持久化
    ├── term-logging/                  # 应用日志级别、格式、轮转及配置持久化
    ├── term-agent/                    # Agent 前台进程及有界屏幕规则识别
    ├── term-mcp/                      # MCP 回环传输：只读工具与显式批准的受限写工具（调用者绑定 + 每动作确认）
    ├── term-workspace/                # 四分区几何求解器 (WorkbenchGeometry)、dock/布局/共享模型；依赖面板契约 crate
    ├── term-util/                     # 无领域依赖的底层工具（shell 路径转义等）
    ├── term-terminal/                 # 自定义 gpui::Element 终端画布 (WindowTextSystem::shape_line + PaintQuad 批处理)
    └── term-app/                      # `metroterm` 二进制入口：组装完整 GPUI 桌面工作台、面板注册表、快捷键动作与无头自检模式
```

**工作台代码组织：** `term-app/src/shell/mod.rs` 保留 `Workbench` 本体、共享类型和模块声明，根视图在 `render.rs`，生命周期与持久化在 `lifecycle/`（`mod.rs`、`persist.rs`）；`chrome/` 放窗口、菜单、弹层、输入、滚动条与状态栏，`layout/` 放四区几何、分割、dock 与 focus，六个面板的 Host 实现分别在 `explorer/`、`files/`、`sender/`、`session/`、`monitor/`、`tunnels/`（主题、锁定状态、状态栏与关闭弹层等共用服务在 `panel_host.rs`），Snippets 渲染在 `snippets.rs`，其余按功能域放在 `sessions/`、`terminal/`、`mcp/`、`settings/`、`dialogs/`，`lock.rs`、`agent.rs` 各自独立；`panel_plugins/` 实现 `PanelPlugin`/`PanelRegistry`，六个面板实体共用一个泛型适配器；应用内弹层与原生弹出窗口共用同一份菜单数据和动作，各自只负责样式与点击分发；单行输入框的键盘与输入法编辑统一在 `term-ui`（`TextEdit`、`ImeTextField`）；GUI 测试在 `gui_tests/`，单元测试在 `tests.rs`。`chrome`、`layout` 与 `Workbench` 通过面板 crate 的公开入口或 `Host` 回调路由面板动作、菜单和弹层，不直接读写面板专属状态字段。按职责调整时保持行为及公共接口；函数和排除测试后的文件长度由 agent 依据 `rules/CODING.md` 自行判断。`bash scripts/tests/test-ssh-gui-lifecycle.sh` 使用隔离 X11 和受控 SSH 服务验证锁屏/关标签敏感提示清理及多标签连接复用。

**依赖方向：** `term-app` 组装各层并依赖六个面板 crate；面板 crate（`term-explorer`、`term-files`、`term-sender`、`term-session`、`term-monitor`、`term-tunnels`）只依赖 `term-panel-api`、`term-core`、`term-theme`、`term-ui`、`term-i18n`、`term-util` 等下层 crate，不依赖 `term-app`，各自定义 `Host` trait 由应用适配器实现。`term-workspace` 保留 dock、布局、几何等共享模型并依赖 `term-panel-api` 引用 `DockPanelView`；`term-core` 保留共享会话与隧道运行时领域，不再包含 Explorer 树或隧道配置模型。`term-terminal` 负责 GPUI 终端渲染和查找栏文案，`term-ui` 负责通用视觉组件，二者复用 `term-theme`；终端和应用层按需使用 `term-i18n`，通用 UI 不处理业务翻译；`term-vt` / `term-core`、锁、日志、Agent、MCP 与布局模块提供领域能力。`term-i18n` 提供不依赖 GPUI 的语言目录；翻译只作用于应用拥有的界面文案，不修改会话名、文件名或终端数据。

**UI 组织与设计：** `term-ui` 的 `design.rs` 定义公共语义颜色和尺寸变量，从 `term-theme::UiTokens` 解析三主题配色；表单、下拉、按钮、弹窗、徽标和紧凑阴影等组件已接入，其他工作台定制色仍使用原 `UiTokens`，尚未全部迁移。设计说明及自动校验的完整变量表见 [`rules/STYLED.md`](STYLED.md)，表中以纯文本列出可复制的三主题色值，新组件复用流程见 [`rules/CODING.md`](CODING.md)。`term-ui` 按 `button.rs`、`dialog.rs`、`form.rs`、`menu.rs`、`tooltip.rs` 和 `icons.rs` 分层，应用持有业务事件；`term-terminal` 不再中转通用 UI 接口。参考 Ant Design 的一致性、亲密性、对齐、按钮层次和即时反馈，在保留 Metro 直角和紧凑尺寸的前提下统一弹窗分组间距、提升表单提示字号，并为删除确认使用清晰的危险操作样式。具体适配、边界和未覆盖的无障碍工作见 [`term-ui/README.md`](../crates/term-ui/README.md)。 工作台原生和内嵌菜单共用 `term-ui` 菜单面板、行与分隔线样式及尺寸；定位、状态和动作仍由工作台负责。终端边栏按物理输出行显示时间戳，软换行续行不重复显示逻辑行号；尚未观察到输出时间的行显示 `--:--:--`，不推测历史时间。选中行的高亮从时间戳/行号栏连续延伸到终端画布，终端底部保留少量留白。公共对话框复用标题栏样式与类别标签，同时保留原生拖动和内嵌标题栏的不同交互。

---

## 3. 三套内置 Metro 配色主题 (Dark / Light / Gold)

- **`Dark`（默认深色）**：深色界面与 `#161616` 终端底色，终端光标使用 `#dedede`；数字采用紫色、时间采用绿色，Shell 指定的绿色可执行文件及青色链接等 ANSI 颜色保持生效。
- **`Light`（原版浅色）**：参照 `bincooo/MetroTerm` 的 `colors.css` 和终端 `scheme.ts`，使用 `#fafafa` 终端与面板、`#e8e8e8` 窗口栏，使用深灰色终端光标 `#333333`、原版橙色图标、绿色状态色及 ANSI 色。原生组件使用相应语义色近似原版。
- **`Gold`（黑金主题）**：`#171614` 暖黑侧栏、`#141310` 终端底色、激活终端标签顶部 `2px` `#d9b45a` 金色强调条，强调条带有一道周期约 4.5 秒的流光动画，光晕在亮带中心两侧对称扩散（`term-ui/motion.rs`，使用场景级精灵位移动画，仅首次绘制、后续帧不重绘窗口和终端网格；遵循系统 `reduce_motion` 时显示静态帧）；顶部菜单栏背景为 `#352b19`→`#211a0f` 上亮下深的静态渐变（仅金色主题生效，Dark/Light 保持纯色）。

| Light Theme | Gold Theme |
| :---: | :---: |
| ![MetroTerm Light](../docs/previews/metroterm-light.svg) | ![MetroTerm Gold](../docs/previews/metroterm-gold.svg) |

---

## 菜单与关于窗口

终端右键菜单图标与其他工作台菜单共用 Metro 图标资源、14px 尺寸及主题色；终端正文右键菜单按复制／粘贴、查找、清屏、选区与输出保存、会话操作和分屏分组，保留图标列、快捷键和不可用状态；保存及会话操作针对右键所在的终端。菜单根据文本测宽，并在屏幕空间不足时限制到可用高度、支持滚动，滚动到末尾时仍保持与其他菜单一致的边缘留白；Linux X11 已验证菜单交互和窄／矮窗口，其他平台与极小显示器仍需实机检查。

View 不再列出左右及底部面板开关，Mode 不再列出主题切换；面板快捷键和首选项中的主题设置仍可使用。Tools 的隧道入口排在最后。关于窗口按版本、后端、运行环境、终端、会话类型和设置目录展示本项目实际信息：当前真实连接为本地 Shell、SSH 直连、原始 TCP、实验性 Telnet 和串口。版本由 workspace 清单统一提供，目前为 `0.0.1`。

本版本号低于之前构建的 `0.1.0`；从已安装的 `0.1.0` 切换到 `0.0.1` 属于包管理器意义上的降级，可能需要显式允许降级。配置目录和文件格式未因版本号变化迁移。

---

