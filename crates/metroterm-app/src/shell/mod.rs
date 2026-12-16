//! Root `Workbench` GPUI Entity assembling all 4 MetroTerm zones + full-width StatusBar,
//! interactive 4px drag splitters, Chinese Metro menus, crisp vector SVG icons, and modal dialogs.

mod dialogs;
#[cfg(test)]
use filer_view::quote_filer_paths;
pub(crate) use filer_view::{
    FILER_MENU_WIDTH, FilerBackend, FilerMenuRow, FilerRow, FilerRowMenuCaps, FilerSource,
    filer_more_menu_base, filer_row_menu, permissions_from_mode,
};
mod lifecycle;
mod render;
mod sessions;
mod settings;
mod terminal;

mod agent;
mod chrome;
mod filer;
#[cfg(test)]
mod gui_tests;
mod layout;
mod lock;
mod mcp;
mod monitor;
mod sender;
#[cfg(test)]
mod tests;
mod tunnels;
use chrome::menus::{
    clear_shortcut_status, explorer_context_rows, monitor_context_rows, popup_menu_height_at_scale,
    terminal_tab_context_rows, terminal_text_context_height, terminal_text_context_rows,
    terminal_text_context_width, top_menu_left,
};
#[cfg(test)]
use chrome::menus::{popup_menu_height, top_menu_height};
#[cfg(test)]
use chrome::popovers::{compact_shadow_hit, shadowed_popup_bounds, submenu_shadowed_popup_bounds};
use chrome::popovers::{
    dismiss_compact_shadow_click, is_context_popup, native_popup_origin,
    shadowed_popup_bounds_scaled, submenu_shadowed_popup_bounds_scaled, workbench_popup_options,
};
use chrome::status::session_status_label;
#[cfg(test)]
use chrome::window::clamp_to_visible_area;
use chrome::window::dialog_select_popup_row_count;
use chrome::window::{apply_shadow_margins, clamp_popup_to_work_area};
use chrome::{ime, opacity};
#[cfg(test)]
use filer::local_copy::copy_filer_entry_checked;
use filer::picker::choose_directory_with_zenity;
#[cfg(test)]
use filer::{filer_column_label, localized_filer_type};
use filer::{local as local_filer, remote as remote_filer, remote_transfer, view as filer_view};
use focus::{FocusOptions, FocusRuntime};
#[cfg(test)]
use layout::panels;
use layout::{focus, split as split_navigation};
use lifecycle::available_local_shells;
use mcp::{control as mcp_control, write as mcp_write};
use monitor::remote as remote_monitor;
use serde::{Deserialize, Serialize};
use sessions::panel_label;
#[cfg(test)]
use sessions::{is_tmux_command, workspace_tooltip};
use settings::appearance::is_builtin_terminal_theme_path;
use split_navigation::{Direction as SplitDirection, split_area_label};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};
use terminal::export::{choose_upload_with_zenity, export_result_message, replace_export};
#[cfg(test)]
use terminal::export::{export_profile_json, inspect_export_target, write_export_no_overwrite};
use zeroize::{Zeroize, Zeroizing};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, AppContext, Bounds, BoxShadow, Context,
    CursorStyle, Decorations, Entity, FocusHandle, Focusable, Hsla, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Render, ResizeEdge, ScrollDelta, ScrollEvent, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, TextRun, Tiling, TitlebarOptions, WeakEntity,
    Window, WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowDecorations,
    WindowHandle, WindowKind, WindowOptions, canvas, div, fill, linear_color_stop, linear_gradient,
    point, prelude::FluentBuilder, px, relative, size,
};
use metroterm_filer::{
    FILER_COLUMN_GAP_PX, FilerSortBy, FilerState, LocalFilerOperationLease, TerminalCwdTracker,
};
use metroterm_i18n::{Language, set_language, tr, tr_legacy};
use metroterm_logging::{AppLogger, LogFormat, LogLevel, LogSettings};
use metroterm_monitor::{
    HostMonitorSampler, ProcessSignal, process_command_line, send_process_signal,
};
use metroterm_sender::{SendGranularity, SenderPanelState, SenderTargetMode};
use metroterm_session::serial::{
    SerialDataBits, SerialFlowControl, SerialParity, SerialSettings, SerialStopBits,
};
use metroterm_session::{
    ConnectionProfile, CredentialNotice, ExplorerTree, FolderPickerRow, ProxySpec,
    SessionAuthPromptKind, SessionRuntimeState, SshAuthPreference, TerminalSessionHandle,
    TransportKind,
};
use metroterm_terminal::{
    BUNDLED_TERMINAL_FONT_FAMILY, DEFAULT_TERMINAL_FONT_LIGATURES, TerminalView,
    register_bundled_terminal_fonts, resolve_monospace_font,
};
use metroterm_theme::{ColorRgba, MetroTheme, MetroThemeMode, TerminalScheme, UiTokens};
use metroterm_ui::{
    FORM_CARET_WIDTH, IconName, METRO_COMPACT_FORM_HEIGHT, METRO_INPUT_ICON_GAP, METRO_INPUT_INSET,
    METRO_MENU_ROW_HEIGHT, METRO_MENU_SEPARATOR_HEIGHT, METRO_SELECT_GAP, PASSWORD_MASK,
    SelectScrollState, create_checkbox, create_dialog_body, create_dialog_content,
    create_dialog_danger_button, create_dialog_embedded_titlebar, create_dialog_footer,
    create_dialog_padded_content, create_dialog_primary_button, create_dialog_scroll_content,
    create_dialog_secondary_button, create_dialog_titlebar, create_drag_preview, create_form_field,
    create_form_hint, create_form_label, create_form_preview, create_form_section,
    create_form_text_input, create_icon, create_icon_button, create_input_icon_slot,
    create_menu_row, create_menu_separator, create_number_field, create_number_step,
    create_number_stepper, create_number_value_area, create_radio, create_scrollbar_geometry,
    create_segmented_group, create_segmented_option, create_select_indicator, create_select_menu,
    create_select_menu_height_at_scale, create_select_option, create_select_popup_rect_fit,
    create_select_scroll_area, create_select_trigger, create_select_value,
    create_status_shortcut_badge, create_switch, create_window_close_button, dialog_border,
    dialog_surface, dismiss_metro_tooltips, masked_offset, masked_text, render_form_text, to_hsla,
    with_metro_table_tooltip, with_metro_tooltip,
};
use metroterm_vt::TerminalGridSize;
use metroterm_workspace::{
    ActiveModal, DockPaneState, DockPanelView, DockWorkspacePanes, DockZone, SnippetEntry,
    WorkbenchGeometry, WorkbenchLayoutState, default_snippets,
};

use crate::actions::{
    ActivateNextTab, ActivatePrevTab, CloseActiveTab, CycleGutterMode, CycleTheme,
    DecreaseFontSize, IncreaseFontSize, NewLocalShellTab, NextWindow, OpenNewConnectionModal,
    PreviousWindow, QuitApp, ResetFontSize, SaveSessionAs, SaveTerminalOutput,
    SaveTerminalSelection, SelectWindow1, SelectWindow2, SelectWindow3, SelectWindow4,
    SelectWindow5, SelectWindow6, SelectWindow7, SelectWindow8, SelectWindow9,
    SendSelectionToSender, ToggleCommandPalette, ToggleFilerSearch, ToggleFindInTerminal,
    ToggleFocusMode, ToggleFooterSender, ToggleLeftPanel, ToggleRightPanel,
    ToggleTerminalFullscreen, TriggerSenderDispatch,
};

// Transparent margin around every client-side window edge. It also hosts the
// window shadow: the blur radius matches this value so the shadow diffuses
// across the whole margin. On Linux it doubles as the edge-resize hit area.
pub(crate) const WINDOW_SHADOW_INSET: f32 = 10.0;
const PREFERENCES_CONTROL_HEIGHT: f32 = METRO_COMPACT_FORM_HEIGHT;
// Shared geometry keeps menu hit targets, separators and popup placement in sync.
const MENU_ROW_HEIGHT: f32 = METRO_MENU_ROW_HEIGHT;
const MENU_PANEL_PADDING: f32 = metroterm_ui::METRO_MENU_PANEL_PADDING;
// Raise the submenu by its border and inset so its first row aligns with the parent row.
const MENU_SUBMENU_RAISE: f32 = MENU_PANEL_PADDING + 1.0;
const MENU_SEPARATOR_HEIGHT: f32 = METRO_MENU_SEPARATOR_HEIGHT;
const MENU_BAR_LEFT: f32 = 6.0;
const MENU_BAR_GAP: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ScrollbarId {
    Explorer,
    Sessions,
    FilerVertical,
    FilerHorizontal,
    Monitor,
    Sender,
    Snippets,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DragTarget {
    LeftWidth,
    RightWidth,
    FooterHeight,
    TerminalSplitResize {
        path: usize,
        vertical: bool,
        start_pos: f32,
        span: f32,
        ratio: f32,
    },
    DockInternalSplit {
        zone: DockZone,
        split_idx: usize,
        start_pos: f32,
        first_span: f32,
        second_span: f32,
    },
    FilerColumnResize {
        col_idx: usize,
        start_x: f32,
        start_width: f32,
    },
    ScrollbarThumb {
        id: ScrollbarId,
        horizontal: bool,
        start_mouse: f32,
        start_offset: f32,
        travel: f32,
    },
}

#[derive(Clone)]
struct ExplorerDrag {
    target: ExplorerTarget,
    label: String,
    icon: IconName,
    ui: UiTokens,
    cursor_offset: gpui::Point<Pixels>,
}

impl Render for ExplorerDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .pl(self.cursor_offset.x + px(12.0))
            .pt(self.cursor_offset.y + px(10.0))
            .child(create_drag_preview(self.label.clone(), self.icon, &self.ui))
    }
}

#[derive(Clone)]
struct TerminalTabDrag {
    id: String,
    workspace: usize,
    label: String,
    icon: IconName,
    ui: UiTokens,
    cursor_offset: gpui::Point<Pixels>,
}

#[derive(Clone)]
struct DockPanelDrag {
    workspace: usize,
    source: (DockZone, usize),
    view: DockPanelView,
    label: String,
    ui: UiTokens,
    cursor_offset: gpui::Point<Pixels>,
}

impl Render for DockPanelDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .pl(self.cursor_offset.x + px(12.0))
            .pt(self.cursor_offset.y + px(10.0))
            .child(create_drag_preview(
                self.label.clone(),
                IconName::Layout,
                &self.ui,
            ))
    }
}

impl Render for TerminalTabDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .pl(self.cursor_offset.x + px(12.0))
            .pt(self.cursor_offset.y + px(10.0))
            .child(create_drag_preview(self.label.clone(), self.icon, &self.ui))
    }
}

/// Drag payload for reordering SSH jump hosts inside the connection form.
#[derive(Clone)]
struct JumpHopDrag {
    index: usize,
    label: String,
    ui: UiTokens,
    cursor_offset: gpui::Point<Pixels>,
    /// Window that started the drag. gpui paints the active drag in every
    /// repainting window, so other windows must not draw a second preview.
    origin: gpui::WindowId,
}

impl Render for JumpHopDrag {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if window.window_handle().window_id() != self.origin {
            return div().into_any_element();
        }
        div()
            .pl(self.cursor_offset.x + px(12.0))
            .pt(self.cursor_offset.y + px(10.0))
            .child(create_drag_preview(
                self.label.clone(),
                IconName::Server,
                &self.ui,
            ))
            .into_any_element()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ActiveTextInput {
    None,
    ExplorerFilter,
    FilerPath,
    FilerSearch,
    MonitorSearch,
    SenderEditor,
    PaletteSearch,
    NewSessionName,
    NewSessionHost,
    NewSessionUser,
    NewSessionIdentityFile,
    NewSessionDefaultShell,
    NewSessionProxyHost,
    NewSessionProxyUser,
    ProxyTestPassword,
    GlobalProxyTestTarget,
    NewSessionPassword,
    JumpHostHost,
    JumpHostUser,
    JumpHostPort,
    JumpHostPassword,
    JumpHostIdentityFile,
    TunnelName,
    TunnelBind,
    TunnelBindPort,
    TunnelTarget,
    TunnelTargetPort,
    NumberField(&'static str),
    FilerOperation,
    WindowName,
    ExplorerName,
    LockPassword,
    LockConfirm,
    LockCurrent,
    SshPassword,
    LogPath,
    TerminalFont,
    UiFont,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ProxyKind {
    #[default]
    None,
    Socks5,
    HttpConnect,
    Global,
    /// Chain through one or more SSH jump hosts, in order.
    JumpHost,
}

impl ProxyKind {
    /// Every kind in menu order; the default (no proxy) is first.
    const ALL: [Self; 5] = [
        Self::None,
        Self::Global,
        Self::Socks5,
        Self::HttpConnect,
        Self::JumpHost,
    ];

    /// Short English label used as a translation key.
    const fn label(self) -> &'static str {
        match self {
            Self::None => "NO PROXY",
            Self::Socks5 => "SOCKS5",
            Self::HttpConnect => "HTTP CONNECT",
            Self::Global => "Session → Proxy…",
            Self::JumpHost => "JUMP HOST",
        }
    }

    /// Short English description shown at the right of each menu row.
    const fn detail(self) -> &'static str {
        match self {
            Self::None => "direct",
            Self::Socks5 => "SOCKS5 proxy",
            Self::HttpConnect => "HTTP CONNECT proxy",
            Self::Global => "through the global proxy",
            Self::JumpHost => "through an SSH session",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FilerOperation {
    CreateFolder,
    Rename,
    Delete,
    Move,
    Copy,
    Permissions,
}

#[derive(Clone)]
struct PreferencesDraft {
    mcp: metroterm_mcp::McpConfig,
    lock_skip_prompt: bool,
    lock_idle_minutes: u32,
    agent_sound_choice: crate::shell::agent::AgentSound,
    agent_sound: crate::shell::agent::AgentSound,
    native_titlebar: bool,
    window_opacity: u8,
    language: Language,
    theme: MetroThemeMode,
    ui_font: Option<String>,
    ui_font_size: u32,
    font_size_px: f32,
    ligatures: bool,
    /// Explicit terminal primary family; `None` follows the automatic stack.
    terminal_font: Option<String>,
    /// `.itermcolors` path override; empty follows the active theme.
    terminal_scheme_path: String,
    bold_text: bool,
    cursor_blink: bool,
    /// 0 follow terminal (DECSCUSR), 1 block, 2 bar, 3 underline.
    cursor_style: u8,
    /// New-session retained-line budget (1,000..=200,000).
    scrollback_lines: u32,
    /// Terminal-area background opacity percent (50..=100).
    background_opacity: u8,
}

#[derive(Clone, Debug)]
struct NumberDraft {
    field: &'static str,
    text: String,
    cursor: usize,
    anchor: usize,
}

impl NumberDraft {
    fn new(field: &'static str, text: String) -> Self {
        let cursor = text.len();
        Self {
            field,
            text,
            cursor,
            anchor: cursor,
        }
    }
    fn selection(&self) -> std::ops::Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }
    fn move_cursor(&mut self, key: &str, extend: bool) {
        let selected = self.selection();
        let next = match key {
            "left" | "arrowleft" => {
                if !extend && !selected.is_empty() {
                    selected.start
                } else {
                    self.cursor.saturating_sub(1)
                }
            }
            "right" | "arrowright" => {
                if !extend && !selected.is_empty() {
                    selected.end
                } else {
                    (self.cursor + 1).min(self.text.len())
                }
            }
            "home" => 0,
            "end" => self.text.len(),
            _ => self.cursor,
        };
        self.cursor = next;
        if !extend {
            self.anchor = next;
        }
    }
    fn edit(&mut self, key: &str, text: Option<&str>, allow_decimal: bool) {
        let selected = self.selection();
        match key {
            "select-all" => {
                self.anchor = 0;
                self.cursor = self.text.len();
            }
            "left" | "arrowleft" | "right" | "arrowright" | "home" | "end" => {
                self.move_cursor(key, false)
            }
            "backspace" | "delete" => {
                let range = if !selected.is_empty() {
                    selected
                } else if key == "backspace" {
                    self.cursor.saturating_sub(1)..self.cursor
                } else {
                    self.cursor..(self.cursor + 1).min(self.text.len())
                };
                self.cursor = range.start;
                self.anchor = self.cursor;
                self.text.replace_range(range, "");
            }
            "insert" => {
                if let Some(input) = text {
                    let unselected = format!(
                        "{}{}",
                        &self.text[..selected.start],
                        &self.text[selected.end..]
                    );
                    let mut seen_dot = unselected.contains('.');
                    let clean: String = input
                        .chars()
                        .filter(|c| {
                            if c.is_ascii_digit() {
                                true
                            } else if *c == '.' && allow_decimal && !seen_dot {
                                seen_dot = true;
                                true
                            } else {
                                false
                            }
                        })
                        .take(32)
                        .collect();
                    if !clean.is_empty() {
                        self.text.replace_range(selected.clone(), &clean);
                        self.cursor = selected.start + clean.len();
                        self.anchor = self.cursor;
                    }
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FloatingPopover {
    TerminalMore,
    TerminalTabContext,
    TerminalTextContext,
    ExplorerContext,
    FilerMore,
    FilerRowContext,
    PaneSettings(DockZone, usize),
    SenderTarget,
    MonitorInterval,
    MonitorProcessContext,
    WindowMenu(usize),
}

#[derive(Clone, Copy, Debug)]
struct TerminalTextMenuRow {
    action: usize,
    icon: Option<IconName>,
    label: &'static str,
    hint: &'static str,
    enabled: bool,
    separator_before: bool,
}

#[derive(Clone)]
struct MonitorProcessTarget {
    tab_id: String,
    workspace: usize,
    remote_lease: Option<metroterm_session::SharedSshLease>,
    safe_actions: bool,
    pid: u32,
    start_ticks: u64,
    name: String,
}

#[derive(Clone, Copy)]
enum MonitorProcessAction {
    Terminate,
    Kill,
    CopyPid,
    CopyName,
    CopyCommand,
}

impl MonitorProcessAction {
    fn permitted(self, target: Option<&MonitorProcessTarget>) -> bool {
        matches!(self, Self::CopyPid | Self::CopyName)
            || target.is_some_and(|target| target.safe_actions)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SubMenuId {
    Recent,
    Log,
    Preferences,
    Zoom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepperHoverPart {
    Box,
    Up,
    Down,
}

#[derive(Clone)]
enum TopMenuRow {
    Separator,
    Item {
        code: u16,
        icon: Option<IconName>,
        checked: bool,
        label: String,
        shortcut: &'static str,
        submenu: Option<SubMenuId>,
        disabled: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TopMenu {
    Session,
    View,
    Mode,
    Tools,
    Window,
    Help,
}

impl TopMenu {
    const ALL: [Self; 6] = [
        Self::Session,
        Self::View,
        Self::Mode,
        Self::Tools,
        Self::Window,
        Self::Help,
    ];

    const fn label_en(self) -> &'static str {
        match self {
            Self::Session => "Session",
            Self::View => "View",
            Self::Mode => "Mode",
            Self::Tools => "Tools",
            Self::Window => "Window",
            Self::Help => "Help",
        }
    }

    fn display_label(self) -> &'static str {
        if self == Self::Window {
            if metroterm_i18n::language() == Language::English {
                "Window"
            } else {
                "窗口"
            }
        } else {
            tr_legacy(self.label_zh())
        }
    }

    const fn label_zh(self) -> &'static str {
        match self {
            Self::Session => "会话",
            Self::View => "视图",
            Self::Mode => "模式",
            Self::Tools => "工具",
            Self::Window => "窗口",
            Self::Help => "帮助",
        }
    }
}

pub struct TerminalTabEntry {
    pub id: String,
    pub title: String,
    default_title: String,
    pub profile: ConnectionProfile,
    pub primary_view: Entity<TerminalView>,
}

// A terminal split is a binary tree; leaves refer to live tab IDs.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
enum TerminalSplit {
    Leaf {
        tab: String,
        #[serde(default)]
        tabs: Vec<String>,
    },
    Branch {
        vertical: bool,
        #[serde(default = "split_default_ratio")]
        ratio: f32,
        first: Box<TerminalSplit>,
        second: Box<TerminalSplit>,
    },
}
fn split_default_ratio() -> f32 {
    0.5
}
impl TerminalSplit {
    fn leaf(tab: String) -> Self {
        Self::Leaf {
            tabs: vec![tab.clone()],
            tab,
        }
    }
    fn contains(&self, id: &str) -> bool {
        match self {
            Self::Leaf { tab, tabs } => tab == id || tabs.iter().any(|item| item == id),
            Self::Branch { first, second, .. } => first.contains(id) || second.contains(id),
        }
    }
    fn leaf_for(&self, id: &str) -> Option<&Self> {
        match self {
            leaf @ Self::Leaf { .. } if leaf.contains(id) => Some(leaf),
            Self::Leaf { .. } => None,
            Self::Branch { first, second, .. } => {
                first.leaf_for(id).or_else(|| second.leaf_for(id))
            }
        }
    }
    /// Number of panes (leaves) in this split tree.
    fn leaf_count(&self) -> usize {
        match self {
            Self::Leaf { .. } => 1,
            Self::Branch { first, second, .. } => first.leaf_count() + second.leaf_count(),
        }
    }
    fn group(&self, id: &str) -> Option<Vec<String>> {
        match self.leaf_for(id)? {
            Self::Leaf { tabs, .. } => Some(tabs.clone()),
            _ => None,
        }
    }
    fn select(&mut self, id: &str) -> bool {
        match self {
            Self::Leaf { tab, tabs } if tab == id || tabs.iter().any(|t| t == id) => {
                *tab = id.to_owned();
                true
            }
            Self::Leaf { .. } => false,
            Self::Branch { first, second, .. } => first.select(id) || second.select(id),
        }
    }
    fn add_to_group(&mut self, existing: &str, id: String) -> bool {
        match self {
            Self::Leaf { tab, tabs } if tab == existing || tabs.iter().any(|t| t == existing) => {
                if !tabs.iter().any(|t| t == &id) {
                    tabs.push(id.clone());
                }
                *tab = id;
                true
            }
            Self::Leaf { .. } => false,
            Self::Branch { first, second, .. } => {
                first.add_to_group(existing, id.clone()) || second.add_to_group(existing, id)
            }
        }
    }
    fn all_ids(&self, out: &mut Vec<String>) {
        match self {
            Self::Leaf { tabs, .. } => out.extend(tabs.iter().cloned()),
            Self::Branch { first, second, .. } => {
                first.all_ids(out);
                second.all_ids(out);
            }
        }
    }
    fn replace_leaf(&mut self, old: &str, replacement: Self) -> bool {
        match self {
            Self::Leaf { tab, .. } if tab == old => {
                *self = replacement;
                true
            }
            Self::Leaf { .. } => false,
            Self::Branch { first, second, .. } => {
                first.replace_leaf(old, replacement.clone())
                    || second.replace_leaf(old, replacement)
            }
        }
    }
    fn leaves(&self, out: &mut Vec<String>) {
        match self {
            Self::Leaf { tab, .. } => out.push(tab.clone()),
            Self::Branch { first, second, .. } => {
                first.leaves(out);
                second.leaves(out);
            }
        }
    }
    fn without(self, id: &str) -> Option<Self> {
        match self {
            Self::Leaf { mut tab, mut tabs } => {
                let position = tabs.iter().position(|item| item == id);
                tabs.retain(|item| item != id);
                if tabs.is_empty() {
                    None
                } else {
                    if tab == id {
                        tab = position
                            .and_then(|i| tabs.get(i))
                            .unwrap_or_else(|| tabs.last().expect("nonempty group"))
                            .clone();
                    }
                    Some(Self::Leaf { tab, tabs })
                }
            }
            Self::Branch {
                vertical,
                ratio,
                first,
                second,
            } => match (first.without(id), second.without(id)) {
                (Some(first), Some(second)) => Some(Self::Branch {
                    vertical,
                    ratio,
                    first: Box::new(first),
                    second: Box::new(second),
                }),
                (Some(node), None) | (None, Some(node)) => Some(node),
                (None, None) => None,
            },
        }
    }
    fn break_tab(self, id: &str) -> Option<Self> {
        let group = self.group(id)?;
        if group.len() < 2 {
            return None;
        }
        let position = group.iter().position(|item| item == id)?;
        let heir = group
            .get(position + 1)
            .or_else(|| position.checked_sub(1).and_then(|p| group.get(p)))?
            .clone();
        let mut tree = self.without(id)?;
        tree.select(&heir);
        let old_pane = tree.leaf_for(&heir)?.clone();
        let replacement = Self::Branch {
            vertical: false,
            ratio: 0.5,
            first: Box::new(old_pane),
            second: Box::new(Self::leaf(id.to_owned())),
        };
        if tree.replace_leaf(&heir, replacement) {
            Some(tree)
        } else {
            None
        }
    }
    fn set_ratio(&mut self, path: usize, ratio: f32) {
        if path == 0 {
            return;
        }
        let mut node = self;
        for shift in (0..(usize::BITS - path.leading_zeros() - 1)).rev() {
            match node {
                Self::Branch { first, second, .. } => {
                    node = if (path >> shift) & 1 == 0 {
                        first
                    } else {
                        second
                    }
                }
                Self::Leaf { .. } => return,
            }
        }
        if let Self::Branch { ratio: current, .. } = node {
            *current = ratio.clamp(0.12, 0.88);
        }
    }
    fn remap(&mut self, ids: &HashMap<String, String>) -> bool {
        match self {
            Self::Leaf { tab, tabs } => {
                if tabs.is_empty() {
                    tabs.push(tab.clone());
                }
                let Some(active) = ids.get(tab).cloned() else {
                    return false;
                };
                let mut mapped = Vec::new();
                for item in tabs.iter() {
                    let Some(id) = ids.get(item) else {
                        return false;
                    };
                    mapped.push(id.clone());
                }
                if !mapped.contains(&active) {
                    return false;
                }
                *tab = active;
                *tabs = mapped;
                true
            }
            Self::Branch { first, second, .. } => first.remap(ids) && second.remap(ids),
        }
    }
}

/// Workspaces live inside the single native application window. The active workspace
/// is held by Workbench; inactive workspaces own their running terminal entities.
struct WorkspaceState {
    layout: WorkbenchLayoutState,
    dock_panes: DockWorkspacePanes,
    tabs: Vec<TerminalTabEntry>,
    active_tab_idx: usize,
    filer: FilerState,
    filer_path_draft: String,
    sender: SenderPanelState,
    terminal_cwds: TerminalCwdTracker,
    terminal_split: Option<TerminalSplit>,
    split_zoomed: bool,
    explorer_filter: String,
    sender_cursor: usize,
}
#[derive(Serialize, Deserialize)]
struct SavedTab {
    #[serde(default)]
    id: String,
    title: String,
    #[serde(default)]
    default_title: Option<String>,
    profile: ConnectionProfile,
}
#[derive(Serialize, Deserialize)]
struct SavedWorkspace {
    name: String,
    layout: WorkbenchLayoutState,
    dock_panes: DockWorkspacePanes,
    tabs: Vec<SavedTab>,
    active_tab_idx: usize,
    filer_follow_terminal: bool,
    #[serde(default)]
    terminal_split: Option<TerminalSplit>,
    #[serde(default)]
    split_zoomed: bool,
}
const fn default_ui_font_size() -> u32 {
    13
}

const fn default_true() -> bool {
    true
}

const fn default_scrollback_lines() -> u32 {
    metroterm_session::TerminalSessionHandle::DEFAULT_SCROLLBACK_LINES as u32
}

const fn default_background_opacity() -> u8 {
    100
}

/// Logical client dimensions of the main window in its normal (non-maximized) state.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct SavedWindowSize {
    width: f32,
    height: f32,
}

impl SavedWindowSize {
    fn valid(self) -> bool {
        self.width.is_finite()
            && self.height.is_finite()
            && (800.0..=16384.0).contains(&self.width)
            && (520.0..=16384.0).contains(&self.height)
    }
}

#[derive(Serialize, Deserialize)]
struct SavedWorkspaces {
    version: u32,
    current_window: usize,
    explorer: ExplorerTree,
    #[serde(default)]
    recent_profile_ids: Vec<String>,
    windows: Vec<SavedWorkspace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    main_window_size: Option<SavedWindowSize>,
    #[serde(default)]
    focus_options: FocusOptions,
    #[serde(default)]
    font_ligatures: bool,
    #[serde(default)]
    ui_font: Option<String>,
    #[serde(default = "default_ui_font_size")]
    ui_font_size: u32,
    #[serde(default)]
    terminal_font: Option<String>,
    #[serde(default)]
    terminal_scheme_path: Option<String>,
    #[serde(default = "default_true")]
    bold_text: bool,
    #[serde(default = "default_true")]
    cursor_blink: bool,
    #[serde(default)]
    cursor_style: u8,
    #[serde(default = "default_scrollback_lines")]
    scrollback_lines: u32,
    #[serde(default = "default_background_opacity")]
    background_opacity: u8,
    #[serde(default = "default_background_opacity")]
    window_opacity: u8,
    #[serde(default)]
    agent_sound_choice: crate::shell::agent::AgentSound,
    #[serde(default)]
    agent_sound: crate::shell::agent::AgentSound,
    #[serde(default)]
    language: Language,
    #[serde(default)]
    native_titlebar: bool,
    #[serde(default)]
    global_proxy: ProxySpec,
    #[serde(default)]
    global_proxy_username: Option<String>,
    #[serde(default)]
    global_proxy_credential_id: Option<String>,
    #[serde(default)]
    default_session: Option<ConnectionProfile>,
    #[serde(default)]
    default_ssh_port: Option<u16>,
    #[serde(default)]
    default_shell: Option<String>,
    #[serde(default)]
    tunnels: Vec<tunnels::Config>,
}

/// Session-side persistence: `~/.metrotermGpu/sessions.json`.
#[derive(Serialize, Deserialize)]
struct SavedSessions {
    version: u32,
    current_window: usize,
    explorer: ExplorerTree,
    #[serde(default)]
    recent_profile_ids: Vec<String>,
    windows: Vec<SavedWorkspace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    main_window_size: Option<SavedWindowSize>,
    #[serde(default)]
    tunnels: Vec<tunnels::Config>,
}

/// Settings-side persistence: `~/.metrotermGpu/settings.json`, including the
/// `lock`/`mcp`/`log` sections that used to live in standalone files.
#[derive(Serialize, Deserialize)]
struct SavedSettings {
    #[serde(default = "default_settings_version")]
    version: u32,
    #[serde(default)]
    focus_options: FocusOptions,
    #[serde(default)]
    font_ligatures: bool,
    #[serde(default)]
    ui_font: Option<String>,
    #[serde(default = "default_ui_font_size")]
    ui_font_size: u32,
    #[serde(default)]
    terminal_font: Option<String>,
    #[serde(default)]
    terminal_scheme_path: Option<String>,
    #[serde(default = "default_true")]
    bold_text: bool,
    #[serde(default = "default_true")]
    cursor_blink: bool,
    #[serde(default)]
    cursor_style: u8,
    #[serde(default = "default_scrollback_lines")]
    scrollback_lines: u32,
    #[serde(default = "default_background_opacity")]
    background_opacity: u8,
    #[serde(default = "default_background_opacity")]
    window_opacity: u8,
    #[serde(default)]
    agent_sound_choice: crate::shell::agent::AgentSound,
    #[serde(default)]
    agent_sound: crate::shell::agent::AgentSound,
    #[serde(default)]
    language: Language,
    #[serde(default)]
    native_titlebar: bool,
    #[serde(default)]
    global_proxy: ProxySpec,
    #[serde(default)]
    global_proxy_username: Option<String>,
    #[serde(default)]
    global_proxy_credential_id: Option<String>,
    #[serde(default)]
    default_session: Option<ConnectionProfile>,
    #[serde(default)]
    default_ssh_port: Option<u16>,
    #[serde(default)]
    default_shell: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lock: Option<metroterm_lock::LockSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mcp: Option<metroterm_mcp::McpConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    log: Option<LogSettings>,
}

fn default_settings_version() -> u32 {
    1
}

impl From<&SavedWorkspaces> for SavedSettings {
    fn from(saved: &SavedWorkspaces) -> Self {
        Self {
            version: 1,
            focus_options: saved.focus_options.clone(),
            font_ligatures: saved.font_ligatures,
            ui_font: saved.ui_font.clone(),
            ui_font_size: saved.ui_font_size,
            terminal_font: saved.terminal_font.clone(),
            terminal_scheme_path: saved.terminal_scheme_path.clone(),
            bold_text: saved.bold_text,
            cursor_blink: saved.cursor_blink,
            cursor_style: saved.cursor_style,
            scrollback_lines: saved.scrollback_lines,
            background_opacity: saved.background_opacity,
            window_opacity: saved.window_opacity,
            agent_sound_choice: saved.agent_sound_choice,
            agent_sound: saved.agent_sound,
            language: saved.language,
            native_titlebar: saved.native_titlebar,
            global_proxy: saved.global_proxy.clone(),
            global_proxy_username: saved.global_proxy_username.clone(),
            global_proxy_credential_id: saved.global_proxy_credential_id.clone(),
            default_session: saved.default_session.clone(),
            default_ssh_port: saved.default_ssh_port,
            default_shell: saved.default_shell.clone(),
            lock: None,
            mcp: None,
            log: None,
        }
    }
}

impl From<SavedWorkspaces> for SavedSessions {
    fn from(saved: SavedWorkspaces) -> Self {
        Self {
            version: saved.version,
            current_window: saved.current_window,
            explorer: saved.explorer,
            recent_profile_ids: saved.recent_profile_ids,
            windows: saved.windows,
            main_window_size: saved.main_window_size,
            tunnels: saved.tunnels,
        }
    }
}

struct WorkWindow {
    name: String,
    state: Option<WorkspaceState>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LockView {
    Setup,
    Locked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowDialog {
    Rename(usize),
    RenameTab(usize),
    Close(usize),
    CloseTabs,
    SignalProcess,
    Exit,
    ReplaceExport,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExportKind {
    Visible,
    Selection,
    Retained,
    RetainedAnsi,
    Profile,
}

struct PendingExport {
    path: std::path::PathBuf,
    content: String,
    kind: ExportKind,
    expected: ExportFingerprint,
}

#[derive(Clone, Debug)]
pub(in crate::shell) enum ExplorerTarget {
    Folder(String),
    Profile(String),
}
#[derive(Clone, Debug)]
enum ExplorerDialog {
    NewFolder(String),
    Rename(ExplorerTarget),
    Delete(ExplorerTarget),
}

type PaneBoundsMap = Rc<RefCell<HashMap<(DockZone, usize), Bounds<Pixels>>>>;

/// Maximum time between the prefix and its next key, independent of periodic UI ticks.
const SHORTCUT_PREFIX_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug)]
struct PendingShortcut {
    generation: u64,
    deadline: Instant,
    workspace: usize,
    tab_id: String,
}

#[derive(Clone)]
struct ResizeRepeat {
    workspace: usize,
    tab_id: String,
    alt: bool,
}

impl ResizeRepeat {
    fn held(&self, modifiers: &gpui::Modifiers) -> bool {
        !modifiers.shift
            && !modifiers.platform
            && if self.alt {
                modifiers.alt && !modifiers.control
            } else {
                modifiers.control && !modifiers.alt
            }
    }
}

#[derive(Default)]
struct ShortcutPrefix {
    generation: u64,
    pending: Option<PendingShortcut>,
}

impl ShortcutPrefix {
    fn start(&mut self, now: Instant, workspace: usize, tab_id: String) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.pending = Some(PendingShortcut {
            generation,
            deadline: now + SHORTCUT_PREFIX_TIMEOUT,
            workspace,
            tab_id,
        });
        generation
    }
    fn cancel(&mut self) -> bool {
        self.pending.take().is_some()
    }
    fn expire(&mut self, generation: u64, now: Instant) -> bool {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.generation == generation && now >= p.deadline)
        {
            self.cancel()
        } else {
            false
        }
    }
    fn valid_for(&self, now: Instant, workspace: usize, tab_id: Option<&str>) -> bool {
        self.pending.as_ref().is_some_and(|p| {
            now < p.deadline && p.workspace == workspace && Some(p.tab_id.as_str()) == tab_id
        })
    }
}

pub struct Workbench {
    pub focus_handle: FocusHandle,
    filer_focus_handle: FocusHandle,
    terminal_cwds: TerminalCwdTracker,
    pub layout: WorkbenchLayoutState,
    pub theme: MetroTheme,
    pub explorer: ExplorerTree,
    pub explorer_filter: String,
    pub filer: FilerState,
    pub filer_path_draft: String,
    pub sender: SenderPanelState,
    pub monitor: HostMonitorSampler,
    remote_monitor: remote_monitor::RemoteMonitorState,
    pub snippets: Vec<SnippetEntry>,
    pub tabs: Vec<TerminalTabEntry>,
    pub active_tab_idx: usize,
    pub dock_panes: DockWorkspacePanes,
    pub monitor_interval_secs: u64,
    monitor_next_at: Option<Instant>,
    monitor_window_visible: bool,
    monitor_visibility_subscription: Option<gpui::Subscription>,
    pub status_message: String,
    pub palette_query: String,
    pub draft_session_name: String,
    pub draft_session_host: String,
    pub draft_session_user: String,
    /// Jump hosts for the session being edited, in connection order. Each hop
    /// carries its own host, port, user, auth method, key path and remember flag.
    pub draft_ssh_jumps: Vec<metroterm_session::SshJump>,
    /// Index of the hop being edited in the custom jump-host dialog; `None`
    /// means the dialog is adding a new hop.
    pub editing_jump_index: Option<usize>,
    pub draft_identity_file: String,
    /// Auth-method-specific draft inputs. The password is masked, never persisted,
    /// and cleared when the method, the target, or the dialog changes.
    pub draft_ssh_password: Zeroizing<String>,
    pub draft_ssh_remember_password: bool,
    /// Passwords typed for custom jump hops, matched to `draft_ssh_jumps` by
    /// endpoint. Ephemeral: never serialized and cleared after a connection.
    pub draft_jump_passwords: Vec<metroterm_session::SshJumpPassword>,
    pub jump_user: String,
    pub jump_host: String,
    pub jump_port: String,
    pub jump_auth: SshAuthPreference,
    pub jump_identity_file: String,
    /// Password typed for the custom hop. Answers that hop's first password
    /// attempt only; never persisted and cleared when the popup closes.
    pub jump_password: Zeroizing<String>,
    pub jump_remember_password: bool,
    pub draft_default_shell: String,
    pub draft_default_ssh_port: u16,
    pub draft_session_port: u16,
    pub draft_local_echo: bool,
    /// Draft for the profile's SFTP browser toggle (SSH sessions only).
    pub draft_sftp_enabled: bool,
    pub draft_serial: SerialSettings,
    draft_proxy_kind: ProxyKind,
    draft_proxy_host: String,
    draft_proxy_username: String,
    proxy_test_password: Zeroizing<String>,
    global_proxy_test_target: String,
    draft_proxy_remember_password: bool,
    /// Opt-in to store the per-session proxy password (not the global proxy one).
    pub draft_session_proxy_remember: bool,
    /// Opaque id of a stored per-session proxy password already on this profile.
    draft_session_proxy_credential_id: Option<String>,
    /// Bumped on every dialog reset so a stale async credential save is ignored.
    session_proxy_save_seq: u64,
    draft_proxy_port: u16,
    global_proxy: ProxySpec,
    global_proxy_username: Option<String>,
    global_proxy_credential_id: Option<String>,
    global_proxy_save_seq: u64,
    global_proxy_saving: bool,
    pub draft_ssh_auth: SshAuthPreference,
    pub draft_transport: TransportKind,
    spawn_real_pty: bool,
    pub font_ligatures: bool,
    ui_font: Option<String>,
    ui_font_size: u32,
    /// Explicit terminal primary family; `None` follows the automatic stack.
    terminal_font: Option<String>,
    /// Persisted `.itermcolors` path; parsed at restore/save, invalid files keep the theme.
    terminal_scheme_path: Option<String>,
    /// Parsed custom scheme currently applied to every terminal view.
    terminal_scheme_custom: Option<TerminalScheme>,
    bold_text: bool,
    cursor_blink: bool,
    /// 0 follow terminal (DECSCUSR), 1 block, 2 bar, 3 underline.
    cursor_style: u8,
    scrollback_lines: u32,
    background_opacity: u8,
    window_opacity: u8,
    window_opacity_supported: bool,
    applied_window_opacity: Option<u8>,
    agent_sound: crate::shell::agent::AgentSound,
    agent_sound_choice: crate::shell::agent::AgentSound,
    mcp: mcp_control::McpControl,
    language: Language,
    native_titlebar: bool,
    requested_decorations: Option<bool>,
    native_decorations_active: bool,
    native_window_title: String,
    preferences_draft: PreferencesDraft,
    active_input: ActiveTextInput,
    ime_field: ActiveTextInput,
    ime_marked: Option<std::ops::Range<usize>>,
    number_draft: Option<NumberDraft>,
    mono_font_family: SharedString,
    sender_cursor: usize,
    edit_field: ActiveTextInput,
    edit_anchor: usize,
    edit_cursor: usize,
    edit_dragging: bool,
    text_viewports: RefCell<HashMap<ActiveTextInput, metroterm_ui::TextViewport>>,
    input_caret_on: bool,
    open_menu: Option<TopMenu>,
    top_menu_bounds: [Rc<Cell<Option<Bounds<Pixels>>>>; 6],
    native_submenu_generation: u64,
    open_submenu: Option<(SubMenuId, f32)>,
    hovered_menu_code: Option<u16>,
    hovered_stepper: Option<(&'static str, StepperHoverPart)>,
    hovered_filer_resizer: Option<usize>,
    hovered_scrollbar: Option<ScrollbarId>,
    sender_target_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    monitor_interval_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    sender_select_scroll: SelectScrollState,
    monitor_select_scroll: SelectScrollState,
    native_workbench_popup_open: bool,
    monitor_search_open: bool,
    monitor_query: String,
    monitor_sort_memory: bool,
    monitor_selected_process: Option<(u32, u64)>,
    monitor_process_target: Option<MonitorProcessTarget>,
    pending_monitor_signal: Option<(MonitorProcessTarget, ProcessSignal)>,
    monitor_process_pos: (f32, f32),
    filer_more_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Row the Filer row menu was opened on: (target, directory, local lease).
    /// The lease is `None` for the SFTP listing, which has no local operations.
    filer_row_context: Option<(
        std::path::PathBuf,
        std::path::PathBuf,
        Option<LocalFilerOperationLease>,
    )>,
    filer_row_context_pos: (f32, f32),
    filer_operation: Option<FilerOperation>,
    filer_operation_owner: Option<LocalFilerOperationLease>,
    filer_operation_paths: Vec<std::path::PathBuf>,
    filer_operation_snapshots: Vec<metroterm_filer::FileSnapshot>,
    filer_operation_directory: Option<std::path::PathBuf>,
    filer_batch_in_progress: bool,
    filer_context_tab: Option<String>,
    remote_filer: remote_filer::RemoteFilerState,
    remote_transfer: remote_transfer::RemoteTransferState,
    tunnels: tunnels::State,
    filer_operation_text: String,
    pane_settings_bounds: PaneBoundsMap,
    pane_split_spans: RefCell<HashMap<(DockZone, usize), f32>>,
    scroll_explorer: ScrollHandle,
    scroll_sessions: ScrollHandle,
    scroll_filer_v: ScrollHandle,
    scroll_filer_h: ScrollHandle,
    pane_tab_scroll: RefCell<HashMap<(usize, usize), (ScrollHandle, String)>>,
    status_workspace_scroll: ScrollHandle,
    status_workspace_active: Cell<Option<usize>>,
    scroll_monitor: ScrollHandle,
    scroll_sender: ScrollHandle,
    #[cfg(test)]
    sender_number_bounds: [Rc<Cell<Option<Bounds<Pixels>>>>; 2],
    scroll_snippets: ScrollHandle,
    menu_anim_seq: u64,
    active_popover: Option<FloatingPopover>,
    dialog_window: Option<(ActiveModal, WindowHandle<MetroDialogWindow>)>,
    suspended_dialogs: Vec<(
        ActiveModal,
        WindowHandle<MetroDialogWindow>,
        ActiveTextInput,
    )>,
    confirmation_window: Option<WindowHandle<dialogs::confirm::NativeCloseConfirmation>>,
    confirmation_saved_input: ActiveTextInput,
    last_window_bounds: Option<Bounds<Pixels>>,
    main_window_size: Option<SavedWindowSize>,
    focus_options: FocusOptions,
    focus_runtime: Option<FocusRuntime>,
    main_window_handle: Option<WindowHandle<Workbench>>,
    focus_menu_revealed: bool,
    focus_top_supported: bool,
    drag_target: Option<DragTarget>,
    next_tab_seq: usize,
    windows: Vec<WorkWindow>,
    current_window: usize,
    window_menu_x: f32,
    window_menu_y: f32,
    window_dialog: Option<WindowDialog>,
    native_confirmation_open: bool,
    confirmation_generation: u64,
    ssh_password_prompt: Option<(
        String,
        TerminalSessionHandle,
        metroterm_session::SessionPasswordPrompt,
    )>,
    ssh_password: Zeroizing<String>,
    ssh_remember_password: bool,
    ssh_prompt: Option<(
        String,
        metroterm_session::TerminalSessionHandle,
        metroterm_session::SessionHostKeyPrompt,
    )>,
    save_in_progress: bool,
    save_epoch: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pending_export: Option<PendingExport>,
    pending_close_tabs: Vec<String>,
    pending_close_workspace: usize,
    window_name_draft: String,
    explorer_context_target: Option<ExplorerTarget>,
    explorer_context_pos: (f32, f32),
    explorer_dialog: Option<ExplorerDialog>,
    explorer_name_draft: String,
    hovered_profile: Option<String>,
    selected_profile: Option<String>,
    selected_folder: Option<String>,
    draft_parent_folder: Option<String>,
    editing_profile_id: Option<String>,
    saving_as_profile: Option<ConnectionProfile>,
    recent_profile_ids: Vec<String>,
    editing_defaults: bool,
    default_session: Option<ConnectionProfile>,
    default_ssh_port: u16,
    default_shell: String,
    terminal_split: Option<TerminalSplit>,
    split_zoomed: bool,
    terminal_split_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    terminal_more_anchor: Option<Bounds<Pixels>>,
    terminal_more_target: Option<String>,
    terminal_context_target: Option<String>,
    terminal_context_pos: (f32, f32),
    tmux_prefix: ShortcutPrefix,
    tmux_resize_repeat: Option<ResizeRepeat>,
    persistence_last: Option<Vec<u8>>,
    persistence_blocked: bool,
    logger: AppLogger,
    log_draft: LogSettings,
    log_error: String,
    log_level_open: bool,
    font_select_open: bool,
    ui_font_select_open: bool,
    lock_settings: metroterm_lock::LockSettings,
    idle_lock_supported: bool,
    lock_view: Option<LockView>,
    lock_error: String,
    lock_broken: bool,
    lock_password: String,
    lock_confirm: String,
    lock_current: String,
    /// Per-field visibility toggles for the lock screen and lock-setup fields.
    pub lock_field_visible: [bool; 3],
    lock_skip_prompt: bool,
}

#[cfg(target_os = "linux")]
fn rename_without_overwrite(
    source: &std::path::Path,
    dest: &std::path::Path,
) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(source.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid source path")
    })?;
    let to = std::ffi::CString::new(dest.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid destination path")
    })?;
    // Atomic no-replace rename: never overwrite a file that appeared after the UI check.
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(target_os = "macos")]
fn rename_without_overwrite(
    source: &std::path::Path,
    dest: &std::path::Path,
) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(source.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid source path")
    })?;
    let to = std::ffi::CString::new(dest.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid destination path")
    })?;
    let rc = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn rename_without_overwrite(
    source: &std::path::Path,
    dest: &std::path::Path,
) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileW(existing: *const u16, new: *const u16) -> i32;
    }
    let from: Vec<u16> = source.as_os_str().encode_wide().collect();
    let to: Vec<u16> = dest.as_os_str().encode_wide().collect();
    if from.contains(&0) || to.contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "path contains NUL",
        ));
    }
    let from: Vec<_> = from.into_iter().chain(std::iter::once(0)).collect();
    let to: Vec<_> = to.into_iter().chain(std::iter::once(0)).collect();
    // MoveFileW without REPLACE_EXISTING fails when destination exists.
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn rename_without_overwrite(
    _source: &std::path::Path,
    _dest: &std::path::Path,
) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "safe rename is not supported on this platform",
    ))
}

enum ExportOutcome {
    Cancelled,
    Saved(std::path::PathBuf, ExportKind),
    Confirm(PendingExport),
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ExportFingerprint {
    length: u64,
    modified: Option<std::time::SystemTime>,
    readonly: bool,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(unix)]
    ctime: (i64, i64),
}

/// Real native OS child dialog window (`WindowKind::Dialog`) hosting all MetroTerm modal UIs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionPopup {
    Shell,
    Folder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DialogSelectPopup {
    Folder,
    Shell,
    LogLevel,
    AgentSound,
    TerminalColors,
    TerminalFont,
    UiFont,
    TunnelSession,
    AuthMethod,
    ProxyKind,
    JumpProfile,
    JumpAuth,
}

#[derive(Clone)]
struct TerminalThemeChoice {
    path: String,
    label: String,
    scheme: Option<TerminalScheme>,
    error: Option<String>,
}

pub struct MetroDialogWindow {
    workbench: Entity<Workbench>,
    focus_draft: FocusOptions,
    #[cfg(test)]
    focus_probes: focus::FocusProbes,
    modal: ActiveModal,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    hovered_stepper: Option<(&'static str, StepperHoverPart)>,
    log_folder_choosing: bool,
    session_popup: Option<SessionPopup>,
    session_shell_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    session_folder_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    session_local_shell: String,
    session_remote_host: String,
    serial_scanning: bool,
    serial_devices: Vec<String>,
    serial_scan_message: String,
    proxy_testing: bool,
    proxy_test_message: String,
    proxy_test_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    proxy_password_visible: bool,
    folder_picker_folded: HashSet<Option<String>>,
    folder_picker_highlight: Option<String>,
    folder_picker_scroll: ScrollHandle,
    log_select_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    font_select_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    ui_font_select_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    font_picker_fonts: Vec<String>,
    /// Error is tied to the path checked, so editing a path does not show stale errors.
    scheme_error: Option<(String, String)>,
    /// Snapshot from the latest successful check; never applied without Save.
    scheme_preview: Option<(String, TerminalScheme)>,
    #[cfg(test)]
    preferences_cancel_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    #[cfg(test)]
    preferences_save_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    #[cfg(test)]
    scrollback_number_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    settings_scroll_drag: Option<(f32, f32, f32)>,
    opacity_slider_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    opacity_slider_dragging: bool,
    #[cfg(test)]
    ligatures_switch_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    terminal_colors_select_open: bool,
    terminal_theme_choices: Vec<TerminalThemeChoice>,
    terminal_theme_scroll: ScrollHandle,
    terminal_colors_highlight: usize,
    terminal_colors_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    mcp_client_tab: usize,
    settings_lock_setup: bool,
    settings_lock_visible: [bool; 3],
    settings_lock_error: String,
    settings_save_error: Option<String>,
    agent_sound_error: String,
    agent_sound_select_open: bool,
    agent_sound_highlight: usize,
    agent_sound_select_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    tunnel_session_select_open: bool,
    tunnel_session_highlight: usize,
    tunnel_session_select_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    auth_method_select_open: bool,
    auth_method_highlight: usize,
    auth_method_select_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    proxy_kind_select_open: bool,
    proxy_kind_highlight: usize,
    proxy_kind_select_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    jump_profile_select_open: bool,
    jump_profile_highlight: usize,
    jump_profile_select_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Whether the modal "custom jump host" popup is open.
    jump_auth_select_open: bool,
    jump_auth_highlight: usize,
    jump_auth_select_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    ssh_password_visible: bool,
    #[cfg(test)]
    agent_sound_preview_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

/// Main menu and nested submenu are separate popup surfaces; actions run on the parent window.
struct NativeTopMenuWindow {
    workbench: WeakEntity<Workbench>,
    parent_window: WindowHandle<Workbench>,
    menu: TopMenu,
    generation: u64,
    submenu: Option<(SubMenuId, u64)>,
}

/// Workbench select choices live in a native popup; actions and state remain on the workbench.
struct WorkbenchNativePopupWindow {
    workbench: WeakEntity<Workbench>,
    parent_window: WindowHandle<Workbench>,
    kind: FloatingPopover,
    generation: u64,
    select_scroll: SelectScrollState,
}

/// Native select popup: business state stays in its parent dialog; it is not clipped by that dialog.
struct DialogSelectPopupWindow {
    dialog: WeakEntity<MetroDialogWindow>,
    last_natural_height: Pixels,
    kind: DialogSelectPopup,
    select_scroll: SelectScrollState,
}
