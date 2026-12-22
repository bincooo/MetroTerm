# term-ui

GPUI 通用视觉组件与设计原语；只依赖 `gpui` 和 `term-theme`，不依赖工作台、终端会话或文件模型。所有组件保持直角；调用方负责业务状态、事件、焦点、校验与本地化。

## 设计变量

`design.rs` 公开 `MetroDesignTokens`、`MetroDesignColors` 和 `MetroDesignMetrics`：调用 `for_mode` 解析主题，或从调用方已有 `UiTokens` 构造以保留覆盖。语义颜色映射 `term-theme` 的唯一调色板，不维护第二套色值；表单、下拉、按钮、弹窗、状态徽标和紧凑阴影已有接入。使用方式、完整三主题表、尺寸和更新命令见 [`rules/STYLED.md`](../../rules/STYLED.md)。其余工作台定制色仍可通过细粒度 `UiTokens` 使用，尚未全部迁移。

## 模块

- `design.rs`：跨主题语义颜色和组件几何变量，依托 `term-theme` 的色值源。

- `button.rs`：图标按钮、主要/次要操作、弹窗按钮、危险操作和窗口关闭按钮。
- `dialog.rs`：弹窗标题栏、正文/滚动区、底栏、底板与边框；原生或自绘边框由调用方决定。
- `form.rs`：字段、标签、提示、复选/单选、分段选择、数字步进器、选择菜单、光标和文本命中。
- `menu.rs`：紧凑菜单行、带对齐图标与快捷键的行、滚动内容容器以及分隔线的视觉外壳；弹层定位、禁用逻辑、快捷键和菜单动作由调用方负责。
- `motion.rs`：参考 [gpui-motion](https://github.com/tecwds/gpui-motion) 设计的通用动画原语，适配本项目 vendored `gpui-pre`（不依赖 `gpui-component`）。`loop_motion` 用 `Animation::repeat_synced` 把循环相位锁到应用共享时钟，`light_sweep_bar` 提供自带裁剪的流光条（金色主题标签顶边使用），并遵循 GPUI 内置的 `reduce_motion` 静态帧回退。`light_sweep_bar` 将光带栅格化为一次性的 SVG 精灵并用场景级 `TimedTransformation` 平移，后续帧只呈现已有场景、不重绘视图；光带从裁剪区左侧外起步，SVG 额外带一段透明尾部，既保证从左侧平滑滑入，也避免初始位姿完全在裁剪区外而被 GPUI 剔除（被剔除的精灵不会注册动画）。`shimmer_text` 提供文字流光（会话面板里工作中的 Agent 名称使用）：按字素着色，只改颜色不改布局，高亮带每 2 秒自左向右扫过一次、限 30fps，`reduce_motion` 下停在不带高亮的首帧。`loop_motion` 循环会每帧重绘整个窗口，`shimmer_text` 同样在挂载期间持续重绘视图，不要在空闲界面常驻挂载。元素 ID 必须稳定且在同级唯一。
- `tooltip.rs`：延迟提示、元数据提示及清理。
- `icons.rs`：嵌入的 Metro SVG 图标注册表、GPUI AssetSource 和渲染入口；资源位于 `assets/icons/`。

弹窗按钮与表单文字由原生 GPUI 实现；按钮提供焦点、键盘激活与无障碍角色，具体动作由调用方负责。Linux 下可运行 `bash scripts/tests/test-native-controls-gui.sh` 验证键盘及首选项鼠标操作（需 Xvfb、openbox、xdotool）。

根模块重新导出组件以便调用；接口文档见各组件的 Rust 注释。分段控件支持两个及以上等宽选项，28px 高，黑白主题采用中性灰，金色主题保留强调色；菜单行 26px。输入框和弹窗按钮保持紧凑规格。可复用的 `TextViewport` 在输入内容超宽时跟随光标横向滚动，并在裁剪区域内提供 UTF-8 字形命中；工作台拥有编辑状态，密码视图只传入掩码。`text_edit.rs` 提供 Unicode 字素及词边界导航，以及各输入框共用的键盘编辑（`TextEdit`）和输入法编辑逻辑（UTF-16 换算、`commit_ime_edit`）；面板视图实现 `ImeTextField` 后用 `impl_ime_text_input!` 接入平台输入法。`create_panel_scrollbar` 是面板列表共用的点击跳转滚动条。下拉触发器和选项不附加 tooltip。触发器、只读选择框和普通选项使用 8px 的文字与尾部图标间距；文字过长时裁剪，`create_select_indicator` 防止图标被挤缩。下拉选项使用 `create_select_option` 行，并用 `create_select_value` 包裹文字，使长标签在水平内边距和尾部标记之前裁剪；目录树等复合选项须自行对可缩小文字区裁剪。`create_select_scroll_area` 提供共享纵向视窗：内容溢出时预留 10px 轨道，显示主题滑块并支持滚轮、点击轨道和拖动；不溢出时不显示轨道。调用者根据实际可用高度判定溢出，并保持 `SelectScrollState` 跨帧复用。

## 图标资源

`IconName`、资源路径及 `include_bytes!` 由同一注册表维护；桌面与 headless 入口均注册 `IconAssets`。其他 GPUI 宿主应在启动时使用 `application.with_assets(term_ui::IconAssets)`，然后用 `create_icon(IconName::Copy, 14.0, color)`，或用 `icon(IconName::Copy)` 再设置尺寸与颜色。资源随二进制嵌入，不从磁盘或网络动态读取；未知路径返回空。终端右键菜单与其他菜单使用相同 14px Metro 图标和主题状态颜色。当前保留图标原始线宽及显式粗线，不采用参考代码针对 Solar 的统一 1x 线宽替换；不同 DPI 的锐利度仍需逐平台视觉验收。

资源注册表封装参考 zeron 的 `crates/ui/src/icons.rs`（MIT，版权声明见 `ZERON-MIT-LICENSE`）；图形基于 MetroTerm 的图标并已调整（Apache-2.0），未引入参考代码中的 Solar 图标或其他资源。

## Ant Design 原则的 Metro 适配

参考 [设计价值](https://ant.design/docs/spec/values)、[亲密性](https://ant.design/docs/spec/proximity)、[对齐](https://ant.design/docs/spec/alignment)、[字体](https://ant.design/docs/spec/font)、[按钮](https://ant.design/docs/spec/buttons)、[信息录入](https://ant.design/docs/spec/data-entry) 和 [反馈](https://ant.design/docs/spec/feedback)：

- **确定性与重复**：抽象表单、菜单行、弹窗、窗口关闭按钮，统一各主题的尺寸、选中和悬停反馈。
- **亲密性与对齐**：字段标签与输入框使用 4px 紧密间距，相关操作 8px，弹窗表单组间 16px；同一窗口中标签、控件和内容使用统一左侧起点。这是适配高密度终端的间距尺度，不是照搬 Ant 的默认规格。
- **可读与层次**：表单说明从 10px 增至 11px；主次操作使用不同外观，永久删除确认使用有文字的红色危险按钮。普通/次要正文和危险按钮的指定颜色组合有对比度测试，未代表所有界面均符合 WCAG。
- **保留 Metro**：不引入圆角、蓝色品牌色或 Web 运行时；保留原先要求的 26px 菜单、28px 分段控件、自适应菜单宽度和系统原生窗口行为。

本项目是 GPUI 桌面端的选择性适配，不是 Ant Design 组件实现；完整键盘导航、辅助技术语义、全部状态对比度以及不同 DPI/平台上的一致性仍需后续审查。

## 组件边界扫描

已剥离复用的窗口关闭按钮及菜单行/分隔线，并把原有根模块中的表单、按钮、弹窗代码归位。`MetroTooltip`、图标等此前已在 UI 库，终端不再对外转发它们，应用直接依赖 UI 库。

工作台的顶层菜单动作/子菜单测量及定位、拖拽排序、滚动条交互、数值编辑、IME、文件/会话/锁屏操作依赖业务或窗口状态，不直接迁入 UI；后续可在交互契约稳定时进一步拆分纯视觉层。终端网格/渲染和终端专用搜索布局继续由 `term-terminal` 持有。
