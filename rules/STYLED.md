# MetroTerm 视觉设计变量与规范

本文记录 GPUI 桌面端实际使用的设计语言、三套主题变量与落地方式。**实现是数值唯一来源**：`metroterm-theme` 的 `UiTokens` 定义原始色值，`metroterm-ui::design` 把通用视觉语义映射到它们；这里的配色表由源码生成，不另外维护一份调色板。请在修改主题或语义角色后运行 `python3 scripts/build/update-style-table.py`，并用 `--check` 检查表格与源码一致。

## 设计原则

- **直角 Metro、高密度但可读**：圆角 0；方形单选标记、紧凑按钮和明确分隔线。表单标签贴近控件，相关操作成组，分组间留空，避免照搬宽松 Web 视觉。
- **按语义而不是按颜色命名**：组件优先使用 `MetroDesignColors` 的表面、文字、边框、状态角色，具体子系统使用 `UiTokens` 的对应角色；不要为组件重复硬编码同一个主题色或按模式散落 `if` 分支。选中、悬停、按下、聚焦和禁用各有可识别反馈。
- **三个主题**：Dark 以中性深灰为基础；Light 以浅灰与白色为基础，分隔拖拽条常态 `#e1e1e1`、悬停加深；Gold 以暖黑、棕灰和金色强调为基础。配色需成对检查文字、控件背景、边框和状态对比；已有对比测试不是全界面的无障碍保证。
- **浮层与提示**：使用主题浮层背景、边线和阴影，保持直角、9px 紧凑透明阴影空间；主菜单、子菜单及右键面板的定位与交互由应用层管理，原生弹窗失败可能退回受父窗口裁切的实现。下拉默认自然高度，仅显式高度才滚动，触发器留间隙。
- **表单与危险操作**：placeholder 使用 `text_placeholder`，比正常文本弱；焦点与悬停边框使用对应变量。危险确认采用白色文字、红色背景和更深的悬停色，与 Light 主题下 `UiTokens::danger_button_ink` 的其他用途区分，不能直接替换。
- **终端语义分离**：`surface_terminal` 是 UI 画布色；终端文字、光标、选择和 16/256 色由 `metroterm-theme::TerminalScheme` 管理，不能混成普通 UI 文字色。Light 光标是中性灰 `#333333`，不能用橙色；用户输出和 ANSI 内容不重新着色或翻译。

## 使用与职责

```rust
use metroterm_ui::{MetroDesignTokens, to_hsla};
use metroterm_theme::MetroThemeMode;

let design = MetroDesignTokens::for_mode(MetroThemeMode::Light);
let background = to_hsla(design.colors.surface_panel);
let foreground = to_hsla(design.colors.text_primary);
let compact_height = design.metrics.compact_control_height;
```

运行中的组件通常已经持有 `&UiTokens`：使用 `MetroDesignTokens::from_ui(ui)` 或 `MetroDesignColors::from_ui(ui)`，保留调用方传入的调色板修改，不重新猜测主题。应用切换主题时重新传入当前 palette、通知视图刷新，不要缓存旧主题的解析结果。`UiTokens` 的完整字段仍为更细粒度的领域角色提供兼容接口；下列语义变量已在表单、下拉、主／危险按钮、弹窗、快捷键徽标和紧凑阴影等公共组件中使用，不代表所有工作台代码都已迁移。

下方颜色值以文本列出，可直接复制。`#rrggbb` 为不透明颜色，`#rrggbbaa` 最后两位为 alpha，`—` 为可选色未设置；实际透明效果受背景和平台合成器影响。`to_hsla` 负责转换到 GPUI，业务状态、动作、数据和本地化仍由调用方管理。

<!-- STYLE-TABLE:START -->

### 公共语义颜色

| `colors` 变量 | 用途 | 源 `UiTokens` | Dark | Light | Gold |
|---|---|---|---|---|---|
| `surface_base` | 工作台底色 | `bg` | `#191919` | `#f3f3f3` | `#171613` |
| `surface_panel` | 内容面板底色 | `panel` | `#1d1d1d` | `#fafafa` | `#1b1a17` |
| `surface_control` | 表单控件底色 | `control_bg` | `#1b1b1b` | `#ffffff` | `#181612` |
| `surface_overlay` | 菜单／提示／弹窗底色 | `menu_bg` | `#1e1e1e` | `#ffffff` | `#1d1b17` |
| `surface_chrome` | 面板／弹窗标题区底色 | `pane_title_bg` | `#202020` | `#f0f0f0` | `#1d1b17` |
| `surface_status` | 状态栏底色 | `status_bar_bg` | `#232323` | `#e8e8e8` | `#1f1c17` |
| `surface_terminal` | 终端画布底色 | `terminal` | `#171717` | `#fafafa` | `#171717` |
| `text_primary` | 主要正文 | `ink` | `#dedede` | `#1e1e1e` | `#ece5d5` |
| `text_secondary` | 次要文字 | `muted` | `#898989` | `#5c5c5c` | `#998f7a` |
| `text_faint` | 弱化文字 | `faint` | `#5a5a5a` | `#8e8e8e` | `#5f584b` |
| `text_control` | 控件文字 | `control_text` | `#bcbcbc` | `#1e1e1e` | `#c9bfa9` |
| `text_placeholder` | 占位文字 | `placeholder` | `#808080` | `#909090` | `#89806d` |
| `border_default` | 普通边线 | `line` | `#3a3a3a` | `#cfcfcf` | `#3b3529` |
| `border_subtle` | 弱分隔线 | `line_soft` | `#2a2a2a` | `#e1e1e1` | `#2a2720` |
| `border_control` | 控件边框 | `control_line` | `#383838` | `#c9c9c9` | `#3e372a` |
| `border_focus` | 控件聚焦／悬停边框 | `control_focus` | `#626262` | `#707070` | `#a88a45` |
| `border_overlay` | 浮层边框 | `menu_line` | `#3a3a3a` | `#d4d4d4` | `#4a3f28` |
| `border_window` | 窗口边框 | `window_border` | `#464646` | `#8c8c8c` | `#5a4c30` |
| `interaction_hover` | 通用悬停 | `hover` | `#262626` | `#ececec` | `#27231c` |
| `interaction_pressed` | 按下／选中反馈 | `active` | `#333333` | `#e3e3e3` | `#352e21` |
| `control_hover` | 控件悬停底色 | `control_hover` | `#222222` | `#f6f6f6` | `#221f19` |
| `overlay_hover` | 菜单选项悬停底色 | `menu_hover` | `#2c2c2c` | `#efefef` | `#2f291f` |
| `overlay_shadow` | 浮层阴影颜色 | `menu_shadow` | `#00000099` | `#0000001f` | `#000000a6` |
| `primary_bg` | 主按钮底色 | `primary_button_bg` | `#c9c9c9` | `#363636` | `#d9b45a` |
| `primary_text` | 主按钮文字 | `primary_button_ink` | `#111111` | `#eeeeee` | `#1a1408` |
| `primary_hover` | 主按钮悬停底色 | `primary_button_hover_bg` | `#eeeeee` | `#111111` | `#f0d48a` |
| `danger_bg` | 危险确认按钮底色 | `danger_button_bg` | `#c4314b` | `#c4314b` | `#c4314b` |
| `danger_text` | 危险确认按钮文字 | UI 固定色 | `#ffffff` | `#ffffff` | `#ffffff` |
| `danger_hover` | 危险确认按钮悬停底色 | UI 固定色 | `#9f253b` | `#9f253b` | `#9f253b` |
| `shortcut_bg` | 快捷键前缀徽标底色 | `status_prefix_bg` | `#bdbdbd` | `#333333` | `#d9b45a` |
| `shortcut_text` | 快捷键前缀徽标文字 | `status_prefix_ink` | `#111111` | `#ffffff` | `#1a1408` |

### 完整主题色目录

以下为 `MetroTheme::for_mode(mode).ui` / `UiTokens` 的全部具名颜色，适合更具体的工作台或组件角色；Gold 未覆盖的值继承 Dark，表格列出最终解析值。`—` 表示 `None`。

| `UiTokens` 字段 | Dark | Light | Gold |
|---|---|---|---|
| `page_bg` | `#171717` | `#ececea` | `#141310` |
| `page_ink` | `#dbdbdb` | `#1e1e1e` | `#dbdbdb` |
| `bg` | `#191919` | `#f3f3f3` | `#171613` |
| `chrome` | `#292929` | `#e8e8e8` | `#24211b` |
| `chrome_2` | `#202020` | `#eeeeee` | `#1d1b17` |
| `panel` | `#1d1d1d` | `#fafafa` | `#1b1a17` |
| `panel_2` | `#171717` | `#f0f0f0` | `#151411` |
| `terminal` | `#171717` | `#fafafa` | `#171717` |
| `xterm_bg` | `#171717` | `#fafafa` | `#171717` |
| `line` | `#3a3a3a` | `#cfcfcf` | `#3b3529` |
| `line_soft` | `#2a2a2a` | `#e1e1e1` | `#2a2720` |
| `ink` | `#dedede` | `#1e1e1e` | `#ece5d5` |
| `ink_active` | `#dedede` | `#1e1e1e` | `#f0d48a` |
| `strong_ink` | `#b8b8b8` | `#1e1e1e` | `#b8b8b8` |
| `muted` | `#898989` | `#5c5c5c` | `#998f7a` |
| `faint` | `#5a5a5a` | `#8e8e8e` | `#5f584b` |
| `hover` | `#262626` | `#ececec` | `#27231c` |
| `active` | `#333333` | `#e3e3e3` | `#352e21` |
| `violet` | `#8a8a8a` | `#9a9a9a` | `#8a6f35` |
| `control_bg` | `#1b1b1b` | `#ffffff` | `#181612` |
| `control_hover` | `#222222` | `#f6f6f6` | `#221f19` |
| `control_line` | `#383838` | `#c9c9c9` | `#3e372a` |
| `control_focus` | `#626262` | `#707070` | `#a88a45` |
| `control_text` | `#bcbcbc` | `#1e1e1e` | `#c9bfa9` |
| `segmented_track` | `#1b1b1b` | `#f0f0f0` | `#252016` |
| `segmented_line` | `#383838` | `#cfcfcf` | `#4a3e2a` |
| `segmented_selected` | `#393939` | `#ffffff` | `#3d3425` |
| `segmented_selected_line` | `#535353` | `#d9d9d9` | `#5b4b32` |
| `segmented_selected_ink` | `#dedede` | `#1e1e1e` | `#f0ce72` |
| `placeholder` | `#808080` | `#909090` | `#89806d` |
| `caret` | `#dedede` | `#333333` | `#ece5d5` |
| `checkbox_mark` | `#e8e8e8` | `#555555` | `#d9b45a` |
| `checkbox_checked_line` | `#6e6e6e` | `#707070` | `#8a6f35` |
| `radio_dot` | `#e8e8e8` | `#555555` | `#d9b45a` |
| `stepper_disabled` | `#4a4a4a` | `#b5b5b5` | `#4e4638` |
| `stepper_normal` | `#b0b0b0` | `#5c5c5c` | `#b8aa8c` |
| `stepper_focus` | `#eeeeee` | `#333333` | `#f6efe0` |
| `stepper_hover` | `#ffffff` | `#1e1e1e` | `#ffffff` |
| `stepper_hover_bg` | `#303238` | `#efefef` | `#302b21` |
| `filter_bg` | `#1b1b1b` | `#ffffff` | `#141310` |
| `filter_line` | `#383838` | `#c9c9c9` | `#2f2a20` |
| `focus_ring` | `#c7c7c7` | `#383838` | `#d9b45a` |
| `primary_button_bg` | `#c9c9c9` | `#363636` | `#d9b45a` |
| `primary_button_ink` | `#111111` | `#eeeeee` | `#1a1408` |
| `primary_button_hover_bg` | `#eeeeee` | `#111111` | `#f0d48a` |
| `danger_button_bg` | `#c4314b` | `#c4314b` | `#c4314b` |
| `danger_button_ink` | `#ffffff` | `#000000` | `#ffffff` |
| `window_border` | `#464646` | `#8c8c8c` | `#5a4c30` |
| `window_chrome_line` | `#111111` | `#cfcfcf` | `#0d0c0a` |
| `window_chrome_ink` | `#c2c2c2` | `#5c5c5c` | `#cfc6b3` |
| `window_name_ink` | `#d3d3d3` | `#1e1e1e` | `#f0d48a` |
| `window_close_hover` | `#c42b1c` | `#c42b1c` | `#c42b1c` |
| `menu_bar_bg` | `#202020` | `#eeeeee` | `#2b2314` |
| `menu_bar_line` | `#3a3a3a` | `#e1e1e1` | `#4a3f28` |
| `menu_item_ink` | `#b9b9b9` | `#333333` | `#c3baa6` |
| `status_bar_bg` | `#232323` | `#e8e8e8` | `#1f1c17` |
| `status_bar_line` | `#111111` | `#cfcfcf` | `#4a3f28` |
| `status_bar_ink` | `#a0a0a0` | `#5c5c5c` | `#a89e88` |
| `status_theme_ink` | `#898989` | `#5c5c5c` | `#d9b45a` |
| `status_prefix_bg` | `#bdbdbd` | `#333333` | `#d9b45a` |
| `status_prefix_ink` | `#111111` | `#ffffff` | `#1a1408` |
| `split_handle_bg` | `#3a3a3a` | `#e1e1e1` | `#3b3529` |
| `split_handle_hover_bg` | `#8a8a8a` | `#b8b8b8` | `#d9b45a` |
| `pane_title_bg` | `#202020` | `#f0f0f0` | `#1d1b17` |
| `pane_title_ink` | `#a7a7a7` | `#5c5c5c` | `#a89e88` |
| `tab_bar_bg` | `#1a1a1a` | `#f0f0f0` | `#181713` |
| `session_tab_ink` | `#989898` | `#5c5c5c` | `#a0967f` |
| `session_tab_hover_bg` | `#1d1d1d` | `#ececec` | `#27231c` |
| `session_tab_active_bg` | `#333333` | `#fafafa` | `#352e21` |
| `session_tab_top_accent` | `—` | `—` | `#d9b45a` |
| `icon_terminal_tab` | `#e27e39` | `#c8621b` | `#d9b45a` |
| `icon_session` | `#db904d` | `#c8621b` | `#db904d` |
| `terminal_toolbar_bg` | `#202020` | `#fafafa` | `#202020` |
| `terminal_breadcrumb_bg` | `#1a1a1a` | `#ffffff` | `#1a1a1a` |
| `terminal_breadcrumb_line` | `#333333` | `#c9c9c9` | `#333333` |
| `terminal_breadcrumb_ink` | `#939393` | `#5c5c5c` | `#939393` |
| `gutter_ink` | `#5a5a5a` | `#a3a3a3` | `#5a5a5a` |
| `gutter_time_ink` | `#747474` | `#9a9a9a` | `#747474` |
| `gutter_current` | `#e06666` | `#c43c3c` | `#e0bd5c` |
| `gutter_picked` | `#f2f2f2` | `#111111` | `#f6efe0` |
| `terminal_line_highlight` | `#ffffff14` | `#0000000f` | `#e8bf5a14` |
| `find_current_bg` | `#23718a` | `#f0c84a` | `#9a7420` |
| `find_other_bg` | `#1f3f4b` | `#f6e7b4` | `#4a3d1c` |
| `tmux_line` | `#3a3a3a` | `#cfcfcf` | `#3b3529` |
| `tmux_focus_line` | `#c9d25e` | `#6f8f00` | `#c9d25e` |
| `accent_online` | `#c9d25e` | `#6f8f00` | `#c9d25e` |
| `status_online_glow` | `#c9d22b22` | `#6f8f0026` | `#c9d22b22` |
| `status_connecting` | `#e3a853` | `#e3a853` | `#e3a853` |
| `status_dot_offline` | `#696969` | `#b5b5b5` | `#696969` |
| `error_dot` | `#d9534f` | `#d9534f` | `#d9534f` |
| `link` | `#8dcaff` | `#1f6fb2` | `#f0ce72` |
| `tunnel_running` | `#5fae6e` | `#5fae6e` | `#d9b45a` |
| `session_quickbar_bg` | `#1b1b1b` | `#fafafa` | `#1a1814` |
| `row_ink` | `#b9b9b9` | `#333333` | `#b9b9b9` |
| `group_row_ink` | `#a6a6a6` | `#444444` | `#a6a6a6` |
| `group_row_hover_bg` | `#282828` | `#ececec` | `#27231c` |
| `tree_row_active_bg` | `#303030` | `#e3e3e3` | `#352e21` |
| `tree_row_active_ink` | `#ededed` | `#1e1e1e` | `#f0d48a` |
| `filer_head_ink` | `#898989` | `#5c5c5c` | `#a89e88` |
| `filer_icon_ink` | `#8a8a8a` | `#7a7a7a` | `#8a8a8a` |
| `filer_selected_bg` | `#333333` | `#e3e3e3` | `#d9b45a24` |
| `mon_cpu` | `#6f9a7c` | `#3f7d52` | `#d9b45a` |
| `mon_mem` | `#6a8fb0` | `#2f6a9a` | `#b89a62` |
| `mon_rx` | `#6a8fb0` | `#2f6a9a` | `#d9b45a` |
| `mon_tx` | `#b88a5c` | `#a5662a` | `#9c8a66` |
| `mon_hot` | `#c45c55` | `#b43c34` | `#c8664a` |
| `mon_track` | `#262626` | `#e6e6e6` | `#2a2720` |
| `sender_play` | `#73b26f` | `#2f8a3a` | `#73b26f` |
| `sender_stop` | `#d06a5f` | `#c0392b` | `#d06a5f` |
| `sender_controls_ink` | `#9a9a9a` | `#5c5c5c` | `#9a9a9a` |
| `sender_field_bg` | `#1b1b1b` | `#f4f4f1` | `#181612` |
| `sender_field_line` | `#383838` | `#aaaaaa` | `#544935` |
| `sender_bg` | `#1a1a1a` | `#fafafa` | `#1a1a1a` |
| `sender_text_bg` | `#1b1b1b` | `#fafafa` | `#1b1b1b` |
| `menu_bg` | `#1e1e1e` | `#ffffff` | `#1d1b17` |
| `menu_line` | `#3a3a3a` | `#d4d4d4` | `#4a3f28` |
| `menu_hover` | `#2c2c2c` | `#efefef` | `#2f291f` |
| `menu_shadow` | `#00000099` | `#0000001f` | `#000000a6` |
| `menu_check` | `#dedede` | `#6a6a6a` | `#d9b45a` |
| `backdrop` | `#000000aa` | `#1e1e1e47` | `#000000aa` |
| `sb_thumb` | `#ffffff33` | `#0000001c` | `#d9b45a38` |
| `sb_thumb_hover` | `#ffffff6b` | `#00000042` | `#d9b45a73` |
| `sb_thumb_active` | `#ffffff8c` | `#00000059` | `#d9b45a99` |

<!-- STYLE-TABLE:END -->

## 尺寸与时间变量

数值是 GPUI 逻辑像素（不是设备像素）；主题目前共用几何，不因颜色模式改变。

| `MetroDesignMetrics` 字段 | 值 | 对应公开常量／用途 |
|---|---:|---|
| `corner_radius` | 0 | Metro 直角 |
| `space_tight` | 4 | `METRO_SPACE_TIGHT`，标签与控件 |
| `space_related` | 8 | `METRO_SPACE_RELATED`，相关操作 |
| `space_group` | 16 | `METRO_SPACE_GROUP`，表单组 |
| `compact_control_height` | 26 | `METRO_COMPACT_FORM_HEIGHT`，输入、弹窗按钮 |
| `segmented_height` | 28 | `METRO_SEGMENTED_HEIGHT`，分段控件 |
| `menu_row_height` | 31 | `METRO_MENU_ROW_HEIGHT` |
| `select_gap` | 6 | `METRO_SELECT_GAP`，触发器与下拉菜单 |
| `compact_shadow_inset` | 6 | `METRO_COMPACT_SHADOW_INSET`，紧凑浮层和提示 |
| `dialog_title_height` | 30 | `METRO_DIALOG_TITLE_HEIGHT` |
| `dialog_footer_height` | 44 | `METRO_DIALOG_FOOTER_HEIGHT` |
| `dialog_horizontal_inset` | 20 | `METRO_DIALOG_HORIZONTAL_INSET` |

其他现有常量：菜单分隔间距 `METRO_MENU_SEPARATOR_HEIGHT=7`，选择菜单行高 `METRO_SELECT_ROW_HEIGHT=26`、内边距 `METRO_SELECT_MENU_PADDING=4`；宽阴影留白 `METRO_POPUP_SHADOW_INSET=20`；提示延迟 `METRO_TOOLTIP_DELAY=1500ms`；提示文字 `METRO_HINT_TEXT_SIZE=11`；表单光标 `FORM_CARET_WIDTH=2`、`FORM_CARET_HEIGHT=14`。工作台四区默认尺寸及基础字号由 `MetroMetrics` 持有；不要为了统一变量改变用户可调整的窗口布局。

## 组件建设与验证

先查 `metroterm-ui` 是否已有合适组件（见 `crates/metroterm-ui/README.md`），其次判断是否提取可复用的视觉外壳，再到调用方实现业务状态与事件；具体流程见 [CODING.md](CODING.md)。新增角色时先检查现有变量，确有必要才在语义层定义，保持主题数据单一来源，补齐 Dark/Light/Gold 和测试，再同步本文。变化必须检查三主题、焦点/悬停/禁用和窄窗口；仅对受影响的行为进行必要 GUI 回归。Wayland、macOS、Windows、不同 DPI 与合成器仍需实机验证。
