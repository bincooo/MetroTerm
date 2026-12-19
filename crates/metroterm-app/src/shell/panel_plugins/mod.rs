//! Plugin seam for dockable panels.
//!
//! Adding a panel takes one `PanelPlugin` implementation plus one
//! `PanelRegistry::register` call at startup: the pane switchers, tab
//! metadata, body dispatch and persisted dock ids all read from the registry,
//! so no dispatch `match`, enum arm or menu list needs editing.
use super::*;

mod system_info;
pub(in crate::shell) use system_info::SystemInfoPanel;

/// Contract implemented by every dockable panel.
pub(in crate::shell) trait PanelPlugin {
    /// Identity used for dock state, selection and persistence. Builtin
    /// panels keep their historical `DockPanelView` variants; extension
    /// panels use `DockPanelView::Custom` with their stable id.
    fn view(&self) -> DockPanelView;

    /// English catalog key for the panel's display name. The localized label
    /// is `tr(self.label_key())`, which matches the legacy
    /// `tr_legacy(view.label_zh())` output for every builtin panel.
    fn label_key(&self) -> &'static str;

    /// Accent color for tabs and switcher rows.
    fn swatch(&self) -> ColorRgba;

    /// Whether the panel appears in pane switcher dropdowns.
    fn show_in_switcher(&self) -> bool;

    /// Render the panel body inside a dock pane.
    fn render_body(&self, wb: &Workbench, cx: &mut Context<Workbench>) -> gpui::AnyElement;
}

/// Body renderer signature for builtin panels.
type RenderFn = fn(&Workbench, &mut Context<Workbench>) -> gpui::AnyElement;

/// Builtin panel adapter: metadata plus the body renderer.
struct BuiltinPanel {
    view: DockPanelView,
    label_key: &'static str,
    switcher: bool,
    render: RenderFn,
}

impl PanelPlugin for BuiltinPanel {
    fn view(&self) -> DockPanelView {
        self.view
    }

    fn label_key(&self) -> &'static str {
        self.label_key
    }

    fn swatch(&self) -> ColorRgba {
        self.view.swatch_color()
    }

    fn show_in_switcher(&self) -> bool {
        self.switcher
    }

    fn render_body(&self, wb: &Workbench, cx: &mut Context<Workbench>) -> gpui::AnyElement {
        (self.render)(wb, cx)
    }
}

fn body_explorer(wb: &Workbench, cx: &mut Context<Workbench>) -> gpui::AnyElement {
    wb.render_explorer_view_body(cx).into_any_element()
}

fn body_filer(wb: &Workbench, cx: &mut Context<Workbench>) -> gpui::AnyElement {
    wb.render_filer_view_body(cx)
}

fn body_sender(wb: &Workbench, cx: &mut Context<Workbench>) -> gpui::AnyElement {
    wb.render_sender_view_body(cx).into_any_element()
}

fn body_sessions(wb: &Workbench, cx: &mut Context<Workbench>) -> gpui::AnyElement {
    wb.render_sessions_view_body(cx).into_any_element()
}

fn body_monitor(wb: &Workbench, cx: &mut Context<Workbench>) -> gpui::AnyElement {
    wb.render_monitor_tab(cx).into_any_element()
}

fn body_snippets(wb: &Workbench, cx: &mut Context<Workbench>) -> gpui::AnyElement {
    wb.render_snippets_tab(cx).into_any_element()
}

fn body_tunnels(wb: &Workbench, cx: &mut Context<Workbench>) -> gpui::AnyElement {
    wb.render_tunnels_tab(cx).into_any_element()
}

/// Ordered registry of panel plugins. Registration order is switcher order
/// after filtering with `show_in_switcher`.
pub(in crate::shell) struct PanelRegistry {
    plugins: Vec<Box<dyn PanelPlugin>>,
}

impl PanelRegistry {
    /// The seven builtin panels, registered in `DockPanelView::SWITCHER_VIEWS`
    /// order first (Snippets and Tunnels hidden from the switcher).
    pub(in crate::shell) fn builtins() -> Self {
        let mut reg = Self {
            plugins: Vec::new(),
        };
        let builtins: [(DockPanelView, &'static str, bool, RenderFn); 7] = [
            (DockPanelView::Explorer, "Explorer", true, body_explorer),
            (DockPanelView::Filer, "Files", true, body_filer),
            (DockPanelView::Sender, "Sender", true, body_sender),
            (DockPanelView::Sessions, "Session", true, body_sessions),
            (DockPanelView::Monitor, "Monitor", true, body_monitor),
            (DockPanelView::Snippets, "Snippets", false, body_snippets),
            (DockPanelView::Tunnels, "Tunnels", false, body_tunnels),
        ];
        for (view, label_key, switcher, render) in builtins {
            reg.register(Box::new(BuiltinPanel {
                view,
                label_key,
                switcher,
                render,
            }));
        }
        reg
    }

    /// Register a panel plugin. Ids must be unique: a duplicate registration
    /// is ignored so re-running startup wiring cannot shadow a builtin.
    pub(in crate::shell) fn register(&mut self, plugin: Box<dyn PanelPlugin>) {
        if self.get(plugin.view()).is_none() {
            self.plugins.push(plugin);
        }
    }

    /// The plugin for a dock view, if it is registered.
    pub(in crate::shell) fn get(&self, view: DockPanelView) -> Option<&dyn PanelPlugin> {
        self.plugins
            .iter()
            .find(|plugin| plugin.view() == view)
            .map(|plugin| &**plugin)
    }

    /// Registered panels shown in pane switcher dropdowns, in registration
    /// order.
    pub(in crate::shell) fn switcher(&self) -> Vec<&dyn PanelPlugin> {
        self.plugins
            .iter()
            .filter(|plugin| plugin.show_in_switcher())
            .map(|plugin| &**plugin)
            .collect()
    }

    /// Localized display name for a dock view (see `PanelPlugin::label_key`).
    pub(in crate::shell) fn label(&self, view: DockPanelView) -> &'static str {
        self.get(view)
            .map_or_else(|| tr_legacy(view.label_zh()), |plugin| tr(plugin.label_key()))
    }

    /// Accent color for a dock view.
    pub(in crate::shell) fn swatch(&self, view: DockPanelView) -> ColorRgba {
        self.get(view)
            .map_or_else(|| view.swatch_color(), PanelPlugin::swatch)
    }
}
