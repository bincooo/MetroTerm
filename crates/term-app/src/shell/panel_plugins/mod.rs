//! Plugin seam for dockable panels.
//!
//! Adding a panel takes one `PanelPlugin` implementation plus one
//! `PanelRegistry::register` call at startup: the pane switchers, tab
//! metadata, body dispatch and persisted dock ids all read from the registry,
//! so no dispatch `match`, enum arm or menu list needs editing.
use super::*;
use gpui::Focusable;

/// Contract implemented by every dockable panel.
pub(in crate::shell) trait PanelPlugin {
    /// Identity used for dock state, selection and persistence. Builtin
    /// panels keep their historical `DockPanelView` variants; extension
    /// panels use `DockPanelView::Custom` with their stable id.
    fn view(&self) -> DockPanelView;

    /// English catalog key for the panel's display name. The localized label
    /// is `i18n(self.label_key())`, which matches the legacy
    /// `i18n(view.label())` output for every builtin panel.
    fn label_key(&self) -> &'static str;

    /// Accent color for tabs and switcher rows.
    fn swatch(&self) -> ColorRgba;

    /// Whether the panel appears in pane switcher dropdowns.
    fn show_in_switcher(&self) -> bool;

    /// Focus handle used while this panel is active.
    fn focus_handle(&self, wb: &Workbench, cx: &App) -> FocusHandle;

    /// Render the panel body inside a dock pane.
    fn render_body(&self, wb: &Workbench, cx: &mut Context<Workbench>) -> gpui::AnyElement;
}

/// A panel that lives in its own GPUI entity and renders itself.
struct EntityPanel<P> {
    view: DockPanelView,
    label_key: &'static str,
    switcher: bool,
    entity: Entity<P>,
}

impl<P: Render + Focusable> PanelPlugin for EntityPanel<P> {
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

    fn focus_handle(&self, _wb: &Workbench, cx: &App) -> FocusHandle {
        self.entity.focus_handle(cx)
    }

    fn render_body(&self, _wb: &Workbench, _cx: &mut Context<Workbench>) -> gpui::AnyElement {
        self.entity.clone().into_any_element()
    }
}

fn entity_panel<P: Render + Focusable>(
    view: DockPanelView,
    label_key: &'static str,
    switcher: bool,
    entity: Entity<P>,
) -> Box<dyn PanelPlugin> {
    Box::new(EntityPanel {
        view,
        label_key,
        switcher,
        entity,
    })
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

    fn focus_handle(&self, wb: &Workbench, _cx: &App) -> FocusHandle {
        wb.focus_handle.clone()
    }

    fn render_body(&self, wb: &Workbench, cx: &mut Context<Workbench>) -> gpui::AnyElement {
        (self.render)(wb, cx)
    }
}

fn body_snippets(wb: &Workbench, cx: &mut Context<Workbench>) -> gpui::AnyElement {
    wb.render_snippets_tab(cx).into_any_element()
}

/// Ordered registry of panel plugins. Registration order is switcher order
/// after filtering with `show_in_switcher`.
pub(in crate::shell) struct PanelRegistry {
    plugins: Vec<Box<dyn PanelPlugin>>,
}

impl PanelRegistry {
    /// Build the builtin registry from the crate-backed panel entities.
    /// Snippets remains the only panel served by the application's builtin adapter.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn builtins(
        explorer: Entity<term_explorer::Panel>,
        files: Entity<term_files::Panel>,
        sender: Entity<term_sender::Panel>,
        session: Entity<term_session::Panel>,
        monitor: Entity<term_monitor::Panel>,
        tunnels: Entity<term_tunnels::Panel>,
    ) -> Self {
        let mut reg = Self {
            plugins: Vec::new(),
        };
        use DockPanelView::{Explorer, Filer, Monitor, Sender, Sessions, Snippets, Tunnels};
        reg.register(entity_panel(Explorer, "Explorer", true, explorer));
        reg.register(entity_panel(Filer, "Files", true, files));
        reg.register(entity_panel(Sender, "Sender", true, sender));
        reg.register(entity_panel(Sessions, "Session", true, session));
        reg.register(entity_panel(Monitor, "Monitor", true, monitor));
        reg.register(Box::new(BuiltinPanel {
            view: Snippets,
            label_key: "Snippets",
            switcher: false,
            render: body_snippets,
        }));
        reg.register(entity_panel(Tunnels, "Tunnels", false, tunnels));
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

    /// Localized display name of a builtin panel without constructing a registry.
    #[cfg(test)]
    pub(in crate::shell) fn builtin_label(view: DockPanelView) -> &'static str {
        i18n(match view {
            DockPanelView::Explorer => "Explorer",
            DockPanelView::Filer => "Files",
            DockPanelView::Sender => "Sender",
            DockPanelView::Sessions => "Session",
            DockPanelView::Monitor => "Monitor",
            DockPanelView::Snippets => "Snippets",
            DockPanelView::Tunnels => "Tunnels",
            DockPanelView::Custom(id) => id,
        })
    }

    /// Localized display name for a dock view (see `PanelPlugin::label_key`).
    pub(in crate::shell) fn label(&self, view: DockPanelView) -> &'static str {
        self.get(view)
            .map_or_else(|| i18n(view.label()), |plugin| i18n(plugin.label_key()))
    }

    /// Accent color for a dock view.
    pub(in crate::shell) fn swatch(&self, view: DockPanelView) -> ColorRgba {
        self.get(view)
            .map_or_else(|| view.swatch_color(), PanelPlugin::swatch)
    }
}
