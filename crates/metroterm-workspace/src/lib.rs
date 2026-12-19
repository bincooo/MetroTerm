//! Workbench layout solver, modal dialog router, and deterministic SVG visual preview exporter.
//!
//! Enforces MetroTerm's exact 4-zone + full-width StatusBar layout:
//! - Left Panel (`340px` default, full body height: Top `资源管理器 / 会话` + Bottom `文件`)
//! - Center Terminal Panel (flex remaining width & height above Footer Sender)
//! - Right Panel (`280px` default: `监控` / `片段` / `隧道`, collapsible)
//! - Footer Panel (`发送器` — spans Center + Right columns above StatusBar)
//! - StatusBar (`26px`, spans FULL window width at bottom)

use metroterm_theme::{ColorRgba, MetroMetrics, MetroTheme, MetroThemeMode};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl RectF {
    #[must_use]
    pub const fn right(self) -> f32 {
        self.x + self.width
    }

    #[must_use]
    pub const fn bottom(self) -> f32 {
        self.y + self.height
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LeftTopTab {
    Explorer,
    #[default]
    Sessions,
}

impl LeftTopTab {
    #[must_use]
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Explorer => "资源管理器",
            Self::Sessions => "会话",
        }
    }

    #[must_use]
    pub const fn swatch_color(self) -> ColorRgba {
        match self {
            Self::Explorer => ColorRgba::rgb(0x9ec458),
            Self::Sessions => ColorRgba::rgb(0x9d6fe8),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LeftSplitCollapse {
    #[default]
    None,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RightPanelTab {
    #[default]
    Monitor,
    Sessions,
    Explorer,
    Filer,
    Snippets,
    Tunnels,
}

impl RightPanelTab {
    pub const ALL: [Self; 6] = [
        Self::Explorer,
        Self::Filer,
        Self::Sessions,
        Self::Monitor,
        Self::Snippets,
        Self::Tunnels,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Monitor => "Monitor",
            Self::Sessions => "Sessions",
            Self::Explorer => "Explorer",
            Self::Filer => "Filer",
            Self::Snippets => "Snippets",
            Self::Tunnels => "Tunnels",
        }
    }

    #[must_use]
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Monitor => "监视器",
            Self::Sessions => "会话",
            Self::Explorer => "资源管理器",
            Self::Filer => "文件",
            Self::Snippets => "片段",
            Self::Tunnels => "隧道",
        }
    }

    #[must_use]
    pub const fn swatch_color(self) -> ColorRgba {
        match self {
            Self::Monitor => ColorRgba::rgb(0xe08358),
            Self::Sessions => ColorRgba::rgb(0x9d6fe8),
            Self::Explorer => ColorRgba::rgb(0x9ec458),
            Self::Filer => ColorRgba::rgb(0x47b897),
            Self::Snippets => ColorRgba::rgb(0xc9b458),
            Self::Tunnels => ColorRgba::rgb(0x56adbc),
        }
    }
}

/// Dockable non-terminal zone around the central terminal canvas (`Left`, `Right`, `Footer`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DockZone {
    Left,
    Right,
    Footer,
}

/// Unified dockable panel content view matching `MetroTerm/src/lib/workspace/layout.ts` (`PanelView`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum DockPanelView {
    Explorer,
    Filer,
    Sender,
    Sessions,
    Monitor,
    Snippets,
    Tunnels,
    /// Extension panel registered through the app's panel plugin registry.
    /// Serializes as `{"Custom": "<id>"}`; builtin variants keep their
    /// historical plain-string wire format.
    Custom(&'static str),
}

/// Leaked once per config load; ids are bounded by the settings file.
fn leak_static_id(id: &str) -> &'static str {
    &*Box::leak(id.to_owned().into_boxed_str())
}

impl<'de> Deserialize<'de> for DockPanelView {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = DockPanelView;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a dock panel id or a {\"Custom\": id} object")
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(match v {
                    "Explorer" => DockPanelView::Explorer,
                    "Filer" => DockPanelView::Filer,
                    "Sender" => DockPanelView::Sender,
                    "Sessions" => DockPanelView::Sessions,
                    "Monitor" => DockPanelView::Monitor,
                    "Snippets" => DockPanelView::Snippets,
                    "Tunnels" => DockPanelView::Tunnels,
                    other => DockPanelView::Custom(leak_static_id(other)),
                })
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let key: String = map
                    .next_key()?
                    .ok_or_else(|| serde::de::Error::invalid_length(0, &self))?;
                let value: String = map.next_value()?;
                if key == "Custom" {
                    Ok(DockPanelView::Custom(leak_static_id(&value)))
                } else {
                    Err(serde::de::Error::unknown_field(&key, &["Custom"]))
                }
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

impl DockPanelView {
    /// Exact 5-item switcher list shown in every pane's top-right `[⚙]` settings dropdown (`image-6.png`).
    pub const SWITCHER_VIEWS: [Self; 5] = [
        Self::Explorer,
        Self::Filer,
        Self::Sender,
        Self::Sessions,
        Self::Monitor,
    ];

    #[must_use]
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Explorer => "资源管理器",
            Self::Filer => "文件",
            Self::Sender => "发送器",
            Self::Sessions => "会话",
            Self::Monitor => "监视器",
            Self::Snippets => "片段",
            Self::Tunnels => "隧道",
            Self::Custom(id) => id,
        }
    }

    #[must_use]
    pub const fn swatch_color(self) -> ColorRgba {
        match self {
            Self::Explorer => ColorRgba::rgb(0x9ec458),
            Self::Filer => ColorRgba::rgb(0x47b897),
            Self::Sender => ColorRgba::rgb(0x4c96e8),
            Self::Sessions => ColorRgba::rgb(0x9d6fe8),
            Self::Monitor => ColorRgba::rgb(0xe08358),
            Self::Snippets => ColorRgba::rgb(0xc9b458),
            Self::Tunnels => ColorRgba::rgb(0x56adbc),
            // Neutral fallback; the app resolves extension panels through the
            // plugin registry for their real accent color.
            Self::Custom(_) => ColorRgba::rgb(0x8a9bb2),
        }
    }
}

/// Single split leaf inside a `DockZone` (`Left`, `Right`, or `Footer`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DockPaneState {
    pub open_tabs: Vec<DockPanelView>,
    pub active_tab: Option<DockPanelView>,
    pub weight: f32,
}

impl DockPaneState {
    #[must_use]
    pub fn new(
        open_tabs: Vec<DockPanelView>,
        active_tab: Option<DockPanelView>,
        weight: f32,
    ) -> Self {
        Self {
            open_tabs,
            active_tab,
            weight,
        }
    }

    #[must_use]
    pub fn empty(weight: f32) -> Self {
        Self {
            open_tabs: Vec::new(),
            active_tab: None,
            weight,
        }
    }

    #[must_use]
    pub fn resolved_active(&self) -> Option<DockPanelView> {
        self.active_tab
            .filter(|t| self.open_tabs.contains(t))
            .or_else(|| self.open_tabs.first().copied())
    }

    /// Remove `view` if present, moving active selection to a neighboring tab.
    fn remove_tab(&mut self, view: DockPanelView) {
        let Some(pos) = self.open_tabs.iter().position(|t| *t == view) else {
            return;
        };
        self.open_tabs.remove(pos);
        if self.active_tab == Some(view) {
            self.active_tab = self
                .open_tabs
                .get(pos.saturating_sub(1))
                .or_else(|| self.open_tabs.first())
                .copied();
        }
    }
}

/// Multi-slot dockable panel tree across Left, Right, and Footer zones (`ContentPanel.tsx` + `layout.ts`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DockWorkspacePanes {
    pub left: Vec<DockPaneState>,
    pub right: Vec<DockPaneState>,
    pub footer: Vec<DockPaneState>,
}

impl Default for DockWorkspacePanes {
    fn default() -> Self {
        Self {
            left: vec![
                DockPaneState::new(
                    vec![DockPanelView::Explorer, DockPanelView::Sessions],
                    Some(DockPanelView::Sessions),
                    0.44,
                ),
                DockPaneState::new(vec![DockPanelView::Filer], Some(DockPanelView::Filer), 0.56),
            ],
            right: vec![DockPaneState::empty(1.0)],
            footer: vec![DockPaneState::new(
                vec![DockPanelView::Sender],
                Some(DockPanelView::Sender),
                1.0,
            )],
        }
    }
}

impl DockWorkspacePanes {
    #[must_use]
    pub fn panes(&self, zone: DockZone) -> &[DockPaneState] {
        match zone {
            DockZone::Left => &self.left,
            DockZone::Right => &self.right,
            DockZone::Footer => &self.footer,
        }
    }

    pub fn panes_mut(&mut self, zone: DockZone) -> &mut Vec<DockPaneState> {
        match zone {
            DockZone::Left => &mut self.left,
            DockZone::Right => &mut self.right,
            DockZone::Footer => &mut self.footer,
        }
    }

    /// Finds which `(DockZone, pane_idx)` currently hosts `view`, if any.
    #[must_use]
    pub fn find_view(&self, view: DockPanelView) -> Option<(DockZone, usize)> {
        for zone in [DockZone::Left, DockZone::Right, DockZone::Footer] {
            for (idx, pane) in self.panes(zone).iter().enumerate() {
                if pane.open_tabs.contains(&view) {
                    return Some((zone, idx));
                }
            }
        }
        None
    }

    /// Opens or moves `view` into `(target_zone, target_idx)` and activates it (`layout.ts::openTab`).
    pub fn select_view_in_pane(
        &mut self,
        target_zone: DockZone,
        target_idx: usize,
        view: DockPanelView,
    ) {
        // 1. Remove `view` from any other pane so each singleton panel view lives in one slot.
        for zone in [DockZone::Left, DockZone::Right, DockZone::Footer] {
            let list = self.panes_mut(zone);
            for (idx, pane) in list.iter_mut().enumerate() {
                if (zone, idx) != (target_zone, target_idx) {
                    pane.remove_tab(view);
                }
            }
        }

        // 2. Ensure target zone has at least one pane, then insert & activate `view`.
        let target_list = self.panes_mut(target_zone);
        if target_list.is_empty() {
            target_list.push(DockPaneState::empty(1.0));
        }
        let clamped_idx = target_idx.min(target_list.len() - 1);
        let pane = &mut target_list[clamped_idx];
        if !pane.open_tabs.contains(&view) {
            pane.open_tabs.push(view);
        }
        pane.active_tab = Some(view);
    }

    /// Move or reorder a singleton panel view, leaving an empty source pane when needed.
    /// `before` must exist in the target; `None` appends. Invalid/stale drags are rejected.
    pub fn move_panel_tab(
        &mut self,
        source: (DockZone, usize),
        view: DockPanelView,
        target: (DockZone, usize),
        before: Option<DockPanelView>,
    ) -> bool {
        let Some(source_pane) = self.panes(source.0).get(source.1) else {
            return false;
        };
        let Some(position) = source_pane.open_tabs.iter().position(|v| *v == view) else {
            return false;
        };
        let Some(target_pane) = self.panes(target.0).get(target.1) else {
            return false;
        };
        if (source != target && target_pane.open_tabs.contains(&view))
            || before.is_some_and(|b| b == view || !target_pane.open_tabs.contains(&b))
        {
            return false;
        }
        let pane = &mut self.panes_mut(source.0)[source.1];
        pane.open_tabs.remove(position);
        if pane.active_tab == Some(view) {
            pane.active_tab = pane
                .open_tabs
                .get(position.min(pane.open_tabs.len().saturating_sub(1)))
                .copied();
        }
        let pane = &mut self.panes_mut(target.0)[target.1];
        let insert = before
            .and_then(|b| pane.open_tabs.iter().position(|v| *v == b))
            .unwrap_or(pane.open_tabs.len());
        pane.open_tabs.insert(insert, view);
        pane.active_tab = Some(view);
        true
    }

    /// Closes a single tab inside `(zone, idx)`. Leaves an `空` (`Empty`) pane if it was the last tab.
    pub fn close_tab_in_pane(&mut self, zone: DockZone, idx: usize, view: DockPanelView) {
        let list = self.panes_mut(zone);
        if let Some(pane) = list.get_mut(idx) {
            pane.remove_tab(view);
        }
    }

    /// Split a pane in half, keeping its tabs and adding an empty adjacent pane.
    /// Existing panes and their relative weights remain unchanged.
    pub fn split_pane(&mut self, zone: DockZone, idx: usize) -> bool {
        let list = self.panes_mut(zone);
        let Some(pane) = list.get_mut(idx) else {
            return false;
        };
        if !pane.weight.is_finite() || pane.weight <= 0.0 {
            return false;
        }
        let half = pane.weight * 0.5;
        pane.weight = half;
        list.insert(idx + 1, DockPaneState::empty(half));
        true
    }

    /// Closes the pane `(zone, idx)` (`×` button at top-right of pane header).
    /// Returns `true` if the zone itself should now be hidden (because its last remaining pane closed).
    pub fn close_pane(&mut self, zone: DockZone, idx: usize) -> bool {
        let list = self.panes_mut(zone);
        if list.len() <= 1 {
            return true;
        }
        let remove_idx = idx.min(list.len() - 1);
        let removed_w = list.remove(remove_idx).weight;
        let neighbor = remove_idx.saturating_sub(1).min(list.len() - 1);
        list[neighbor].weight += removed_w;
        Self::normalize_weights(list);
        false
    }

    /// Adjusts the relative split weights between `idx` and `idx + 1` given `pair_first_fraction` in `[0.0..=1.0]`.
    pub fn resize_adjacent_pair(&mut self, zone: DockZone, idx: usize, pair_first_fraction: f32) {
        let list = self.panes_mut(zone);
        if idx + 1 >= list.len() {
            return;
        }
        let combined = (list[idx].weight + list[idx + 1].weight).max(0.05);
        let frac = pair_first_fraction.clamp(0.18, 0.82);
        list[idx].weight = combined * frac;
        list[idx + 1].weight = combined * (1.0 - frac);
        Self::normalize_weights(list);
    }

    /// Computes pixel sizes along the zone's split axis (`avail_span` excludes `splitter_px * (n - 1)`).
    #[must_use]
    pub fn compute_pane_spans(zone_panes: &[DockPaneState], avail_span: f32) -> Vec<f32> {
        if zone_panes.is_empty() {
            return Vec::new();
        }
        if zone_panes.len() == 1 {
            return vec![avail_span.max(0.0)];
        }
        let total_w: f32 = zone_panes.iter().map(|p| p.weight.max(0.05)).sum();
        let mut spans: Vec<f32> = zone_panes
            .iter()
            .map(|p| (avail_span * (p.weight.max(0.05) / total_w)).floor())
            .collect();
        let used: f32 = spans.iter().sum();
        if let Some(last) = spans.last_mut() {
            *last = (*last + (avail_span - used)).max(0.0);
        }
        spans
    }

    fn normalize_weights(list: &mut [DockPaneState]) {
        let sum: f32 = list.iter().map(|p| p.weight.max(0.05)).sum();
        if sum > 0.0 {
            for p in list {
                p.weight = p.weight.max(0.05) / sum;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GutterMode {
    Hidden,
    LineNumbers,
    Timestamps,
    #[default]
    DualTimeAndLine,
}

impl GutterMode {
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::DualTimeAndLine => Self::LineNumbers,
            Self::LineNumbers => Self::Timestamps,
            Self::Timestamps => Self::Hidden,
            Self::Hidden => Self::DualTimeAndLine,
        }
    }

    #[must_use]
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::DualTimeAndLine => "时间戳 + 行号",
            Self::LineNumbers => "仅行号",
            Self::Timestamps => "仅时间戳",
            Self::Hidden => "隐藏边距",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActiveModal {
    CommandPalette,
    FocusMode,
    NewSession,
    Settings,
    LogSettings,
    ProxySettings,
    Tunnels,
    Snippets,
    About,
    McpApproval,
    /// Custom SSH jump host, opened as its own dialog over the session form.
    JumpHost,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyRoutingMode {
    #[default]
    Local,
    Remote,
}

impl KeyRoutingMode {
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Local => Self::Remote,
            Self::Remote => Self::Local,
        }
    }

    #[must_use]
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Local => "本地模式",
            Self::Remote => "远程模式",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnippetEntry {
    pub id: String,
    pub title: String,
    pub category: String,
    pub command: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshTunnelSpec {
    pub id: String,
    pub name: String,
    pub kind: TunnelKind,
    pub bind_addr: String,
    pub target_addr: String,
    pub active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TunnelKind {
    LocalForward,
    RemoteForward,
    DynamicSocks5,
}

impl TunnelKind {
}

const fn default_keyword_highlight() -> bool {
    true
}

/// Resizable workbench layout parameters persisted across sessions.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkbenchLayoutState {
    pub theme_mode: MetroThemeMode,
    pub left_panel_visible: bool,
    pub right_panel_visible: bool,
    pub footer_sender_visible: bool,
    pub focus_mode: bool,
    #[serde(default = "default_keyword_highlight")]
    pub menu_bar_visible: bool,
    #[serde(default = "default_keyword_highlight")]
    pub terminal_toolbar_visible: bool,
    #[serde(default = "default_keyword_highlight")]
    pub status_bar_visible: bool,
    pub terminal_fullscreen: bool,
    pub left_width: f32,
    pub right_width: f32,
    pub footer_height: f32,
    pub left_explorer_ratio: f32,
    #[serde(default)]
    pub left_split_collapse: LeftSplitCollapse,
    #[serde(default)]
    pub footer_upper_collapsed: bool,
    pub left_top_tab: LeftTopTab,
    pub right_tab: RightPanelTab,
    pub gutter_mode: GutterMode,
    #[serde(default = "default_keyword_highlight")]
    pub highlight_keywords: bool,
    pub key_routing: KeyRoutingMode,
    pub locked: bool,
    pub font_size_px: f32,
    pub active_modal: Option<ActiveModal>,
}

impl Default for WorkbenchLayoutState {
    fn default() -> Self {
        let m = MetroMetrics::default();
        Self {
            theme_mode: MetroThemeMode::Dark,
            left_panel_visible: true,
            right_panel_visible: true,
            footer_sender_visible: true,
            focus_mode: false,
            menu_bar_visible: true,
            terminal_toolbar_visible: true,
            status_bar_visible: true,
            terminal_fullscreen: false,
            left_width: m.left_panel_default_width,
            right_width: m.right_panel_default_width,
            footer_height: m.footer_sender_default_height,
            left_explorer_ratio: 0.44,
            left_split_collapse: LeftSplitCollapse::None,
            footer_upper_collapsed: false,
            left_top_tab: LeftTopTab::Sessions,
            right_tab: RightPanelTab::Monitor,
            gutter_mode: GutterMode::DualTimeAndLine,
            highlight_keywords: true,
            key_routing: KeyRoutingMode::Local,
            locked: false,
            font_size_px: m.terminal_font_size,
            active_modal: None,
        }
    }
}

impl WorkbenchLayoutState {
    pub fn clamp_sizes(&mut self) {
        let m = MetroMetrics::default();
        self.left_width = self.left_width.clamp(m.panel_min_width, 620.0);
        self.right_width = self.right_width.clamp(m.panel_min_width, 520.0);
        self.footer_height = self.footer_height.clamp(m.sender_min_height, 420.0);
        self.left_explorer_ratio = self.left_explorer_ratio.clamp(0.22, 0.78);
        self.font_size_px = self.font_size_px.round().clamp(10.0, 24.0);
    }

    #[must_use]
    pub fn solve_geometry(&self, window_w: f32, window_h: f32) -> WorkbenchGeometry {
        self.solve_geometry_with_chrome(
            window_w,
            window_h,
            MetroMetrics::default().window_chrome_height,
        )
    }

    /// Solve layout with an explicit client chrome height (zero for a native title bar).
    #[must_use]
    pub fn solve_geometry_with_chrome(
        &self,
        window_w: f32,
        window_h: f32,
        chrome_height: f32,
    ) -> WorkbenchGeometry {
        let m = MetroMetrics::default();
        let chrome_height = chrome_height.max(0.0);
        let top_h = chrome_height
            + if self.menu_bar_visible {
                m.menu_bar_height
            } else {
                0.0
            };
        let status_h = if self.status_bar_visible {
            m.status_bar_height
        } else {
            0.0
        };
        let body_h = (window_h - top_h - status_h).max(120.0);

        let show_side_panels = !self.terminal_fullscreen;
        let left_w = if show_side_panels && self.left_panel_visible {
            self.left_width.min((window_w - 360.0).max(0.0))
        } else {
            0.0
        };
        let left_sep = if show_side_panels {
            m.splitter_hairline
        } else {
            0.0
        };

        let main_x = left_w + left_sep;
        let main_w = (window_w - main_x).max(200.0);

        let footer_sep = if show_side_panels {
            m.splitter_hairline
        } else {
            0.0
        };
        let footer_h = if show_side_panels && self.footer_sender_visible {
            if self.footer_upper_collapsed {
                (body_h - footer_sep).max(0.0)
            } else {
                self.footer_height.min((body_h - 160.0).max(0.0))
            }
        } else {
            0.0
        };
        let upper_h = (body_h - footer_h - footer_sep).max(0.0);

        let right_w = if show_side_panels && self.right_panel_visible {
            self.right_width.min((main_w - 180.0).max(0.0))
        } else {
            0.0
        };
        let right_sep = if show_side_panels {
            m.splitter_hairline
        } else {
            0.0
        };
        let center_w = (main_w - right_w - right_sep).max(160.0);

        WorkbenchGeometry {
            window_chrome: RectF {
                x: 0.0,
                y: 0.0,
                width: window_w,
                height: chrome_height,
            },
            menu_bar: RectF {
                x: 0.0,
                y: chrome_height,
                width: window_w,
                height: if self.menu_bar_visible {
                    m.menu_bar_height
                } else {
                    0.0
                },
            },
            left_panel: RectF {
                x: 0.0,
                y: top_h,
                width: left_w,
                height: body_h,
            },
            terminal_panel: RectF {
                x: main_x,
                y: top_h,
                width: center_w,
                height: upper_h,
            },
            right_panel: RectF {
                x: main_x + center_w + right_sep,
                y: top_h,
                width: right_w,
                height: upper_h,
            },
            footer_sender_panel: RectF {
                x: main_x,
                y: top_h + upper_h + footer_sep,
                width: main_w,
                height: footer_h,
            },
            status_bar: RectF {
                x: 0.0,
                y: window_h - status_h,
                width: window_w,
                height: status_h,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkbenchGeometry {
    pub window_chrome: RectF,
    pub menu_bar: RectF,
    pub left_panel: RectF,
    pub terminal_panel: RectF,
    pub right_panel: RectF,
    pub footer_sender_panel: RectF,
    pub status_bar: RectF,
}

#[must_use]
pub fn default_snippets() -> Vec<SnippetEntry> {
    vec![
        SnippetEntry {
            id: "snip-1".into(),
            title: "Journalctl Follow Errors".into(),
            category: "Systemd".into(),
            command: "journalctl -p err..alert -f".into(),
        },
        SnippetEntry {
            id: "snip-2".into(),
            title: "Listening TCP Sockets".into(),
            category: "Network".into(),
            command: "ss -tulpn".into(),
        },
        SnippetEntry {
            id: "snip-3".into(),
            title: "Container Resource Stats".into(),
            category: "Docker".into(),
            command: "docker stats --no-stream".into(),
        },
        SnippetEntry {
            id: "snip-4".into(),
            title: "Kubernetes Failing Pods".into(),
            category: "K8s".into(),
            command: "kubectl get pods -A --field-selector=status.phase!=Running".into(),
        },
    ]
}

/// No tunnel is created until a real forwarding backend exists.
#[must_use]
pub fn default_tunnels() -> Vec<SshTunnelSpec> {
    Vec::new()
}

/// Exports a pixel-accurate `0px`-radius SVG blueprint of the MetroTerm workbench in any theme mode.
#[must_use]
pub fn render_workbench_svg(mode: MetroThemeMode, width: f32, height: f32) -> String {
    let layout = WorkbenchLayoutState {
        theme_mode: mode,
        ..Default::default()
    };
    let theme = MetroTheme::for_mode(mode);
    let c = &theme.ui;
    let g = layout.solve_geometry(width, height);
    let w = width as i32;
    let h = height as i32;

    let bg_app = c.bg.to_css_hex();
    let bg_panel = c.panel.to_css_hex();
    let bg_header = c.pane_title_bg.to_css_hex();
    let bg_elevated = c.chrome.to_css_hex();
    let bg_input = c.control_bg.to_css_hex();
    let bg_terminal = c.terminal.to_css_hex();
    let line = c.line.to_css_hex();
    let split_bg = c.split_handle_bg.to_css_hex();
    let line_soft = c.line_soft.to_css_hex();
    let ink = c.ink.to_css_hex();
    let ink_muted = c.muted.to_css_hex();
    let placeholder = c.placeholder.to_css_hex();
    let accent = c
        .session_tab_top_accent
        .unwrap_or(c.icon_terminal_tab)
        .to_css_hex();
    let play_col = c.sender_play.to_css_hex();
    let ok = c.accent_online.to_css_hex();
    let gutter_time = c.gutter_time_ink.to_css_hex();
    let gutter_cur = c.gutter_current.to_css_hex();

    let splitter_px = theme.metrics.splitter_hairline as i32;
    let lx = g.left_panel.x as i32;
    let ly = g.left_panel.y as i32;
    let lw = g.left_panel.width as i32;
    let lh = g.left_panel.height as i32;
    let explorer_h = (((lh - splitter_px) as f32) * layout.left_explorer_ratio) as i32;
    let filer_y = ly + explorer_h + splitter_px;
    let filer_h = lh - explorer_h - splitter_px;

    let tx = g.terminal_panel.x as i32;
    let ty = g.terminal_panel.y as i32;
    let tw = g.terminal_panel.width as i32;
    let th = g.terminal_panel.height as i32;

    let rx = g.right_panel.x as i32;
    let ry = g.right_panel.y as i32;
    let rw = g.right_panel.width as i32;
    let rh = g.right_panel.height as i32;

    let fx = g.footer_sender_panel.x as i32;
    let fy = g.footer_sender_panel.y as i32;
    let fw = g.footer_sender_panel.width as i32;
    let fh = g.footer_sender_panel.height as i32;

    let sy = g.status_bar.y as i32;
    let sh = g.status_bar.height as i32;

    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" shape-rendering="crispEdges">
  <style>
    .ui {{ font-family: 'Segoe UI', 'Noto Sans CJK SC', system-ui, sans-serif; font-size: 12px; fill: {ink}; }}
    .muted {{ font-family: 'Segoe UI', 'Noto Sans CJK SC', system-ui, sans-serif; font-size: 11px; fill: {ink_muted}; }}
    .placeholder {{ font-family: 'Segoe UI', 'Noto Sans CJK SC', system-ui, sans-serif; font-size: 11px; fill: {placeholder}; }}
    .mono {{ font-family: 'JetBrains Mono', 'DejaVu Sans Mono', monospace; font-size: 12.5px; fill: {ink}; }}
    .mono-sm {{ font-family: 'JetBrains Mono', 'DejaVu Sans Mono', monospace; font-size: 11px; fill: {ink_muted}; }}
    .mono-time {{ font-family: 'JetBrains Mono', 'DejaVu Sans Mono', monospace; font-size: 11px; fill: {gutter_time}; }}
  </style>
  <rect x="0" y="0" width="{w}" height="{h}" fill="{bg_app}" />

  <!-- WindowChrome (30px, centered bash — localhost, no left About icon) -->
  <rect x="0" y="0" width="{w}" height="30" fill="{bg_header}" />
  <line x1="0" y1="29.5" x2="{w}" y2="29.5" stroke="{line}" />
  <text x="{}" y="19" text-anchor="middle" class="muted">bash — localhost</text>
  <line x1="{}" y1="15" x2="{}" y2="15" stroke="{ink_muted}" stroke-width="1.3" />
  <rect x="{}" y="11" width="9" height="8" fill="none" stroke="{ink_muted}" stroke-width="1.3" />
  <path d="M{} 11 L{} 19 M{} 11 L{} 19" stroke="{ink_muted}" stroke-width="1.3" />

  <!-- MenuBar (28px, Chinese menus + right SVG tools) -->
  <rect x="0" y="30" width="{w}" height="28" fill="{bg_panel}" />
  <line x1="0" y1="57.5" x2="{w}" y2="57.5" stroke="{line}" />
  <text x="14" y="48" class="ui">会话      视图      模式      工具      窗口      帮助</text>
  <rect x="{}" y="34" width="24" height="20" fill="{bg_elevated}" stroke="{line}" />
  <circle cx="{}" cy="43" r="3.8" fill="none" stroke="{ink}" stroke-width="1.3" />
  <rect x="{}" y="34" width="60" height="20" fill="{bg_elevated}" stroke="{line}" />
  <text x="{}" y="48" class="ui">隧道</text>
  <rect x="{}" y="34" width="76" height="20" fill="{bg_elevated}" stroke="{line}" />
  <text x="{}" y="48" class="ui">专注模式</text>

  <!-- LeftPanel (340px): Top (资源管理器 / 会话) + Bottom (文件) -->
  <rect x="{lx}" y="{ly}" width="{lw}" height="{lh}" fill="{bg_panel}" />
  <rect x="{}" y="{ly}" width="{}" height="{}" fill="{split_bg}" />
  <rect x="0" y="{ly}" width="{lw}" height="27" fill="{bg_header}" />
  <rect x="10" y="{}" width="8" height="8" fill="#9ec458" />
  <text x="24" y="{}" class="muted">资源管理器</text>
  <rect x="104" y="{ly}" width="72" height="27" fill="{bg_panel}" />
  <line x1="104" y1="{}.5" x2="176" y2="{}.5" stroke="{accent}" stroke-width="2" />
  <rect x="114" y="{}" width="8" height="8" fill="#9d6fe8" />
  <text x="128" y="{}" class="ui">会话  ×</text>
  <rect x="8" y="{}" width="{}" height="26" fill="{bg_input}" stroke="{line}" />
  <text x="16" y="{}" class="placeholder">筛选打开的标签页</text>
  <text x="12" y="{}" class="muted">2 个打开的标签页</text>
  <rect x="0" y="{}" width="{lw}" height="30" fill="{bg_elevated}" />
  <rect x="0" y="{}" width="2" height="30" fill="{accent}" />
  <text x="28" y="{}" class="ui">bash</text>
  <text x="220" y="{}" class="muted">本地 · bash</text>
  <rect x="{}" y="{}" width="6" height="6" fill="{ok}" />
  <text x="28" y="{}" class="ui">NUC5</text>
  <text x="192" y="{}" class="muted">nuc5@192.168.30.20</text>

  <!-- Bottom Filer Pane (文件 ×) -->
  <rect x="0" y="{}" width="{lw}" height="{}" fill="{split_bg}" />
  <rect x="0" y="{filer_y}" width="{lw}" height="27" fill="{bg_header}" />
  <rect x="10" y="{}" width="8" height="8" fill="#47b897" />
  <text x="24" y="{}" class="ui">文件  ×</text>
  <rect x="8" y="{}" width="{}" height="24" fill="{bg_input}" stroke="{line}" />
  <text x="14" y="{}" class="mono-sm">/home/user</text>
  <text x="12" y="{}" class="muted">名称 ▾</text>
  <text x="222" y="{}" class="muted">修改日期</text>
  <line x1="0" y1="{}.5" x2="{lw}" y2="{}.5" stroke="{line_soft}" />
  <text x="28" y="{}" class="ui">crates</text><text x="220" y="{}" class="mono-sm">2026/11/25 01:14</text>
  <text x="28" y="{}" class="ui">docs</text><text x="220" y="{}" class="mono-sm">2026/11/25 01:18</text>
  <text x="28" y="{}" class="ui">Cargo.toml</text><text x="220" y="{}" class="mono-sm">2026/11/25 01:10</text>
  <text x="28" y="{}" class="ui">README.md</text><text x="220" y="{}" class="mono-sm">2026/11/25 01:20</text>
  <rect x="0" y="{}" width="{lw}" height="24" fill="{bg_header}" />
  <text x="10" y="{}" class="muted">18 项  15.9 MB · 4 个隐藏</text>

  <!-- Center TerminalPanel (alacritty_terminal + Dual [HH:MM:SS] + Line Gutter) -->
  <rect x="{tx}" y="{ty}" width="{tw}" height="{th}" fill="{bg_terminal}" />
  <rect x="{tx}" y="{ty}" width="{tw}" height="27" fill="{bg_header}" />
  <rect x="{tx}" y="{ty}" width="110" height="27" fill="{bg_terminal}" />
  <line x1="{tx}" y1="{}.5" x2="{}" y2="{}.5" stroke="{accent}" stroke-width="2" />
  <text x="{}" y="{}" class="ui">bash</text>
  <rect x="{}" y="{}" width="6" height="6" fill="{ok}" />
  <rect x="{tx}" y="{}" width="{tw}" height="39" fill="{bg_panel}" />
  <line x1="{tx}" y1="{}.5" x2="{}" y2="{}.5" stroke="{line}" />
  <rect x="{}" y="{}" width="{}" height="26" fill="{bg_input}" stroke="{line_soft}" />
  <text x="{}" y="{}" class="muted">Shell sessions  ›  Local  ›  bash</text>
  <rect x="{tx}" y="{}" width="112" height="{}" fill="{bg_panel}" />
  <line x1="{}.5" y1="{}" x2="{}.5" y2="{}" stroke="{line_soft}" />
  <text x="{}" y="{}" class="mono-time">[03:20:35]</text><text x="{}" y="{}" class="mono-sm">  1</text>
  <text x="{}" y="{}" class="mono-time">[03:20:35]</text><text x="{}" y="{}" class="mono-sm">  2</text>
  <text x="{}" y="{}" class="mono-time">[03:20:36]</text><text x="{}" y="{}" class="mono-sm" fill="{gutter_cur}">  3</text>
  <text x="{}" y="{}" class="mono" fill="{play_col}">user@localhost ~/metroterm</text>
  <text x="{}" y="{}" class="mono" fill="{ok}">❯ cargo test --workspace  # 14 passed (alacritty_terminal + GPUI)</text>
  <text x="{}" y="{}" class="mono">❯ █</text>

  <!-- RightPanel (280px: 监控 / 片段 / 隧道) -->
  <rect x="{rx}" y="{ry}" width="{rw}" height="{rh}" fill="{bg_panel}" />
  <rect x="{}" y="{ry}" width="{}" height="{}" fill="{split_bg}" />
  <rect x="{rx}" y="{ry}" width="{rw}" height="27" fill="{bg_header}" />
  <rect x="{}" y="{}" width="8" height="8" fill="#e08358" />
  <text x="{}" y="{}" class="ui">监控  ×      片段      隧道</text>
  <text x="{}" y="{}" class="muted">CPU 利用率 (60s)</text>
  <rect x="{}" y="{}" width="{}" height="40" fill="{bg_input}" stroke="{line}" />
  <polyline fill="none" stroke="{accent}" stroke-width="1.5" points="{}" />
  <text x="{}" y="{}" class="muted">内存 · 6.4 / 16.0 GB (40%)</text>
  <rect x="{}" y="{}" width="{}" height="10" fill="{bg_input}" stroke="{line}" />
  <rect x="{}" y="{}" width="102" height="10" fill="{play_col}" />

  <!-- FooterSenderPanel (发送器 — spans Center + Right columns) -->
  <rect x="{fx}" y="{}" width="{fw}" height="{}" fill="{split_bg}" />
  <rect x="{fx}" y="{fy}" width="{fw}" height="{fh}" fill="{bg_panel}" />
  <rect x="{fx}" y="{fy}" width="{fw}" height="27" fill="{bg_header}" />
  <rect x="{}" y="{}" width="8" height="8" fill="#4c96e8" />
  <text x="{}" y="{}" class="ui">发送器  ×</text>
  <rect x="{}" y="{}" width="26" height="22" fill="{bg_elevated}" stroke="{line}" />
  <polygon points="{},{} {},{} {},{}" fill="{play_col}" />
  <rect x="{}" y="{}" width="26" height="22" fill="{bg_elevated}" stroke="{line}" />
  <rect x="{}" y="{}" width="8" height="8" fill="{ink_muted}" />
  <text x="{}" y="{}" class="muted">按:  [✓] 行   [ ] 字符     次数: [   1 ▴▾ ]    间隔: [ 1.00 s ▴▾ ]    目标: [ 当前会话 ▾ ]</text>
  <rect x="{}" y="{}" width="{}" height="{}" fill="{bg_input}" stroke="{line}" />
  <text x="{}" y="{}" class="mono-sm">  1</text>

  <!-- Full-Width StatusBar (26px) -->
  <rect x="0" y="{sy}" width="{w}" height="{sh}" fill="{bg_header}" />
  <line x1="0" y1="{}.5" x2="{w}" y2="{}.5" stroke="{line}" />
  <text x="28" y="{}" class="muted">就绪 · alacritty_terminal 0.26.0 · {}</text>
  <text x="{}" y="{}" class="muted">窗口 132×36      Ln 3, Ch 3      本地模式      🔒      ☾</text>
</svg>"##,
        w / 2,
        w - 96,
        w - 86,
        w - 62,
        w - 32,
        w - 24,
        w - 24,
        w - 32,
        w - 184,
        w - 172,
        w - 154,
        w - 134,
        w - 88,
        w - 68,
        lw,
        splitter_px,
        lh,
        ly + 9,
        ly + 18,
        ly,
        ly,
        ly + 9,
        ly + 18,
        ly + 34,
        lw - 16,
        ly + 51,
        ly + 78,
        ly + 88,
        ly + 88,
        ly + 107,
        ly + 107,
        lw - 20,
        ly + 100,
        ly + 137,
        ly + 137,
        filer_y - splitter_px,
        splitter_px,
        filer_y + 9,
        filer_y + 18,
        filer_y + 34,
        lw - 16,
        filer_y + 50,
        filer_y + 74,
        filer_y + 74,
        filer_y + 80,
        filer_y + 80,
        filer_y + 100,
        filer_y + 100,
        filer_y + 122,
        filer_y + 122,
        filer_y + 144,
        filer_y + 144,
        filer_y + 166,
        filer_y + 166,
        filer_y + filer_h - 24,
        filer_y + filer_h - 8,
        ty,
        tx + 110,
        ty,
        tx + 28,
        ty + 18,
        tx + 82,
        ty + 11,
        ty + 27,
        ty + 66,
        tx + tw,
        ty + 66,
        tx + 124,
        ty + 34,
        tw - 190,
        tx + 134,
        ty + 51,
        ty + 67,
        th - 67,
        tx + 112,
        ty + 67,
        tx + 112,
        ty + th,
        tx + 8,
        ty + 92,
        tx + 84,
        ty + 92,
        tx + 8,
        ty + 114,
        tx + 84,
        ty + 114,
        tx + 8,
        ty + 136,
        tx + 84,
        ty + 136,
        tx + 124,
        ty + 92,
        tx + 124,
        ty + 114,
        tx + 124,
        ty + 136,
        rx - splitter_px,
        splitter_px,
        rh,
        rx + 10,
        ry + 9,
        rx + 24,
        ry + 18,
        rx + 12,
        ry + 48,
        rx + 12,
        ry + 56,
        rw - 24,
        sparkline_points(rx + 14, ry + 90, rw - 28),
        rx + 12,
        ry + 120,
        rx + 12,
        ry + 128,
        rw - 24,
        rx + 12,
        ry + 128,
        fy - splitter_px,
        splitter_px,
        fx + 10,
        fy + 9,
        fx + 24,
        fy + 18,
        fx + 10,
        fy + 33,
        fx + 19,
        fy + 39,
        fx + 19,
        fy + 49,
        fx + 28,
        fy + 44,
        fx + 42,
        fy + 33,
        fx + 51,
        fy + 40,
        fx + 84,
        fy + 48,
        fx + 8,
        fy + 62,
        fw - 16,
        fh - 70,
        fx + 16,
        fy + 80,
        sy,
        sy,
        sy + 17,
        mode.label(),
        w - 375,
        sy + 17,
    )
}

fn sparkline_points(x0: i32, y_bottom: i32, width: i32) -> String {
    const SAMPLES: [i32; 16] = [
        8, 12, 10, 18, 22, 15, 19, 28, 24, 16, 20, 26, 21, 17, 23, 19,
    ];
    let step = (width as f32) / ((SAMPLES.len() - 1) as f32);
    SAMPLES
        .iter()
        .enumerate()
        .map(|(i, v)| format!("{:.1},{}", x0 as f32 + (i as f32) * step, y_bottom - v))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn no_default_tunnels_claim_to_be_running() {
        assert!(super::default_tunnels().is_empty());
    }

    use super::*;

    #[test]
    fn solves_exact_four_zone_and_full_width_statusbar_geometry() {
        let mut state = WorkbenchLayoutState::default();
        let g = state.solve_geometry(1440.0, 900.0);
        assert_eq!(g.left_panel.width, 340.0);
        assert_eq!(g.right_panel.width, 280.0);
        assert_eq!(g.status_bar.width, 1440.0);
        assert_eq!(g.status_bar.height, 26.0);
        // 4px layout drag handles between panels
        assert_eq!(g.terminal_panel.x - g.left_panel.right(), 4.0);
        assert_eq!(g.right_panel.x - g.terminal_panel.right(), 4.0);
        assert_eq!(g.footer_sender_panel.y - g.terminal_panel.bottom(), 4.0);
        // Footer spans Center + Right columns (not Left panel)
        assert_eq!(g.footer_sender_panel.x, g.terminal_panel.x);
        assert!((g.footer_sender_panel.right() - g.right_panel.right()).abs() < 0.01);

        let svg = render_workbench_svg(MetroThemeMode::Dark, 1440.0, 900.0);
        assert!(svg.contains("<svg"));
        assert!(svg.contains("发送器"));

        state.focus_mode = true;
        state.left_panel_visible = false;
        state.right_panel_visible = false;
        state.footer_sender_visible = false;
        let focus = state.solve_geometry(1440.0, 900.0);
        assert_eq!(focus.left_panel.width, 0.0);
        assert_eq!(focus.right_panel.width, 0.0);
        assert_eq!(focus.footer_sender_panel.height, 0.0);
    }

    #[test]
    fn native_titlebar_geometry_uses_no_client_chrome() {
        let mut state = WorkbenchLayoutState::default();
        let custom = state.solve_geometry(1440.0, 900.0);
        let native = state.solve_geometry_with_chrome(1440.0, 900.0, 0.0);
        assert_eq!(native.window_chrome.height, 0.0);
        assert_eq!(native.menu_bar.y, 0.0);
        assert_eq!(
            native.left_panel.y,
            custom.left_panel.y - custom.window_chrome.height
        );
        assert_eq!(
            native.terminal_panel.height,
            custom.terminal_panel.height + custom.window_chrome.height
        );
        assert_eq!(native.status_bar.y, custom.status_bar.y);
        state.focus_mode = true;
        state.menu_bar_visible = false;
        let focused = state.solve_geometry_with_chrome(1440.0, 900.0, 0.0);
        assert_eq!(focused.menu_bar.height, 0.0);
        assert_eq!(focused.terminal_panel.y, 0.0);
    }

    #[test]
    fn collapsed_panels_keep_permanent_4px_edge_handles_for_drag_recovery() {
        let state = WorkbenchLayoutState {
            left_panel_visible: false,
            right_panel_visible: false,
            footer_sender_visible: false,
            ..Default::default()
        };
        let g = state.solve_geometry(1440.0, 900.0);
        assert_eq!(g.left_panel.width, 0.0);
        // 4px left splitter remains docked at x = 0..4
        assert_eq!(g.terminal_panel.x, 4.0);
        assert_eq!(g.right_panel.width, 0.0);
        // 4px right splitter remains docked at x = 1436..1440
        assert_eq!(g.terminal_panel.right(), 1436.0);
        assert_eq!(g.footer_sender_panel.height, 0.0);
        // 4px footer splitter remains docked above the 26px status bar
        assert_eq!(g.terminal_panel.bottom(), 870.0);
    }

    #[test]
    fn dock_split_preserves_tabs_weights_and_can_close() {
        for zone in [DockZone::Left, DockZone::Right, DockZone::Footer] {
            let mut docks = DockWorkspacePanes::default();
            let before = docks.panes(zone).to_vec();
            assert!(!docks.split_pane(zone, before.len()));
            assert!(docks.split_pane(zone, 0));
            let after = docks.panes(zone);
            assert_eq!(after.len(), before.len() + 1);
            assert_eq!(after[0].open_tabs, before[0].open_tabs);
            assert_eq!(after[0].active_tab, before[0].active_tab);
            assert!(after[1].open_tabs.is_empty());
            assert!((after[0].weight - before[0].weight / 2.0).abs() < 0.0001);
            assert!((after[1].weight - before[0].weight / 2.0).abs() < 0.0001);
            assert_eq!(&after[2..], &before[1..]);
            assert!(!docks.close_pane(zone, 1));
            assert_eq!(docks.panes(zone).len(), before.len());
            assert!((docks.panes(zone)[0].weight - before[0].weight).abs() < 0.0001);
        }
    }

    #[test]
    fn dock_drag_reorders_moves_and_rejects_stale_targets() {
        use DockPanelView::{Explorer, Filer, Sessions};
        use DockZone::{Left, Right};
        let mut docks = DockWorkspacePanes::default();
        assert!(docks.move_panel_tab((Left, 0), Sessions, (Left, 0), Some(Explorer)));
        assert_eq!(docks.left[0].open_tabs, vec![Sessions, Explorer]);
        assert_eq!(docks.left[0].active_tab, Some(Sessions));
        assert!(docks.move_panel_tab((Left, 0), Sessions, (Left, 1), Some(Filer)));
        assert_eq!(docks.left[0].open_tabs, vec![Explorer]);
        assert_eq!(docks.left[0].active_tab, Some(Explorer));
        assert_eq!(docks.left[1].open_tabs, vec![Sessions, Filer]);
        assert_eq!(docks.left[1].active_tab, Some(Sessions));
        assert!(docks.move_panel_tab((Left, 0), Explorer, (Right, 0), None));
        assert!(docks.left[0].open_tabs.is_empty());
        assert_eq!(docks.left[0].active_tab, None);
        let before = docks.clone();
        assert!(!docks.move_panel_tab((Left, 0), Explorer, (Right, 0), None));
        assert!(!docks.move_panel_tab((Right, 0), Explorer, (Left, 1), Some(Explorer)));
        assert!(!docks.move_panel_tab((Right, 0), Explorer, (Left, 9), None));
        assert_eq!(docks, before);
    }

    #[test]
    fn dock_panes_switch_views_across_all_zones() {
        let mut docks = DockWorkspacePanes::default();
        assert_eq!(
            DockPanelView::SWITCHER_VIEWS.map(DockPanelView::label_zh),
            ["资源管理器", "文件", "发送器", "会话", "监视器"]
        );
        assert_eq!(docks.left.len(), 2);
        assert_eq!(docks.left[1].resolved_active(), Some(DockPanelView::Filer));

        docks.select_view_in_pane(DockZone::Left, 1, DockPanelView::Monitor);
        assert_eq!(
            docks.left[1].resolved_active(),
            Some(DockPanelView::Monitor)
        );
        docks.select_view_in_pane(DockZone::Right, 0, DockPanelView::Filer);
        assert_eq!(docks.right[0].resolved_active(), Some(DockPanelView::Filer));
        assert!(!docks.left[1].open_tabs.contains(&DockPanelView::Filer));

        // Closing the only right pane hides the right zone.
        assert!(docks.close_pane(DockZone::Right, 0));
    }
}

#[cfg(test)]
mod plugin_compat {
    use super::*;

    /// Registry labels (`tr(key)`) must equal the legacy tab labels
    /// (`tr_legacy(label_zh())`) for every builtin panel, so the app's
    /// plugin registry can own panel naming without changing any rendered
    /// string.
    #[test]
    fn builtin_panel_labels_agree_across_legacy_and_catalog_keys() {
        for (view, key) in [
            (DockPanelView::Explorer, "Explorer"),
            (DockPanelView::Filer, "Files"),
            (DockPanelView::Sender, "Sender"),
            (DockPanelView::Sessions, "Session"),
            (DockPanelView::Monitor, "Monitor"),
            (DockPanelView::Snippets, "Snippets"),
            (DockPanelView::Tunnels, "Tunnels"),
        ] {
            assert_eq!(
                metroterm_i18n::tr_legacy(view.label_zh()),
                metroterm_i18n::tr(key),
                "{view:?}"
            );
        }
    }

    /// Builtin wire format stays plain strings and extension panels
    /// round-trip through `{"Custom": id}`.
    #[test]
    fn dock_panel_view_wire_format_stays_compatible() {
        assert_eq!(
            serde_json::to_string(&DockPanelView::Explorer).unwrap(),
            "\"Explorer\""
        );
        assert_eq!(
            serde_json::to_string(&DockPanelView::Tunnels).unwrap(),
            "\"Tunnels\""
        );
        let v: DockPanelView = serde_json::from_str("\"Filer\"").unwrap();
        assert_eq!(v, DockPanelView::Filer);
        let v: DockPanelView = serde_json::from_str("\"clock\"").unwrap();
        assert_eq!(v, DockPanelView::Custom("clock"));
        let s = serde_json::to_string(&DockPanelView::Custom("system-info")).unwrap();
        assert_eq!(s, "{\"Custom\":\"system-info\"}");
        let v: DockPanelView = serde_json::from_str(&s).unwrap();
        assert_eq!(v, DockPanelView::Custom("system-info"));
    }

    /// Workspaces saved before the plugin seam keep loading unchanged.
    #[test]
    fn dock_pane_state_loads_pre_plugin_workspaces() {
        let state: DockPaneState = serde_json::from_str(
            r#"{"open_tabs":["Explorer","Filer"],"active_tab":"Filer","weight":0.5}"#,
        )
        .unwrap();
        assert_eq!(
            state.open_tabs,
            vec![DockPanelView::Explorer, DockPanelView::Filer]
        );
        assert_eq!(state.active_tab, Some(DockPanelView::Filer));
    }
}
