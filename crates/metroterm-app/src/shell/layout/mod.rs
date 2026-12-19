use super::*;

pub(in crate::shell) mod focus;
pub(in crate::shell) mod panels;
pub(in crate::shell) mod split;

impl Workbench {
    pub(in crate::shell) fn is_zone_visible(&self, zone: DockZone) -> bool {
        match zone {
            DockZone::Left => self.layout.left_panel_visible,
            DockZone::Right => self.layout.right_panel_visible,
            DockZone::Footer => self.layout.footer_sender_visible,
        }
    }

    pub(in crate::shell) fn set_zone_visible(&mut self, zone: DockZone, visible: bool) {
        match zone {
            DockZone::Left => self.layout.left_panel_visible = visible,
            DockZone::Right => self.layout.right_panel_visible = visible,
            DockZone::Footer => {
                self.layout.footer_sender_visible = visible;
                if !visible {
                    self.layout.footer_upper_collapsed = false;
                }
            }
        }
    }

    pub(in crate::shell) fn is_dock_view_visible(&self, view: DockPanelView) -> bool {
        if view == DockPanelView::Monitor && !self.monitor_window_visible {
            return false;
        }
        if self.layout.terminal_fullscreen || self.lock_view.is_some() {
            return false;
        }
        for zone in [DockZone::Left, DockZone::Right, DockZone::Footer] {
            if !self.is_zone_visible(zone) {
                continue;
            }
            if self
                .dock_panes
                .panes(zone)
                .iter()
                .any(|p| p.resolved_active() == Some(view))
            {
                return true;
            }
        }
        false
    }

    pub(in crate::shell) fn select_dock_view(
        &mut self,
        zone: DockZone,
        pane_idx: usize,
        view: DockPanelView,
    ) {
        self.dock_panes.select_view_in_pane(zone, pane_idx, view);
        self.set_zone_visible(zone, true);
        if view == DockPanelView::Monitor {
            self.sample_monitor();
        }
        self.status_message = format!("已切换为 {} 面板", view.label_zh());
    }

    pub(in crate::shell) fn open_dock_view_in_zone(&mut self, zone: DockZone, view: DockPanelView) {
        let idx = self
            .dock_panes
            .find_view(view)
            .filter(|(z, _)| *z == zone)
            .map_or(0, |(_, i)| i);
        self.select_dock_view(zone, idx, view);
    }

    pub(in crate::shell) fn close_dock_pane(&mut self, zone: DockZone, pane_idx: usize) {
        let label = self
            .dock_panes
            .panes(zone)
            .get(pane_idx)
            .and_then(DockPaneState::resolved_active)
            .map_or("空", DockPanelView::label_zh);
        if self.dock_panes.close_pane(zone, pane_idx) {
            self.set_zone_visible(zone, false);
        }
        self.status_message = format!("{label} 面板已关闭");
    }

    pub(in crate::shell) fn scroll_handle_for(&self, id: ScrollbarId) -> &ScrollHandle {
        match id {
            ScrollbarId::Explorer => &self.scroll_explorer,
            ScrollbarId::Sessions => &self.scroll_sessions,
            ScrollbarId::FilerVertical => &self.scroll_filer_v,
            ScrollbarId::FilerHorizontal => &self.scroll_filer_h,
            ScrollbarId::Monitor => &self.scroll_monitor,
            ScrollbarId::Sender => &self.scroll_sender,
            ScrollbarId::Snippets => &self.scroll_snippets,
        }
    }

    /// Resolves right-aligned popup rectangle `(left, width, top, opens_down)` anchored to a pane's `[⚙]` button.
        /// Fit a popup to a `Bounds` anchor inside the popover content area:
    /// the `Bounds`-based convenience form of
    /// [`Self::resolve_pane_settings_popup_rect`].
    pub fn popup_rect_for_bounds(
        b: Bounds<Pixels>,
        content_left: f32,
        content_top: f32,
        menu_w: f32,
        menu_h: f32,
        win_w: f32,
        win_h: f32,
    ) -> (f32, f32, f32, bool) {
        Self::resolve_pane_settings_popup_rect(
            b.origin.x / px(1.0) - content_left,
            b.origin.y / px(1.0) - content_top,
            b.size.width / px(1.0),
            b.size.height / px(1.0),
            menu_w,
            menu_h,
            win_w,
            win_h,
        )
    }

#[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn resolve_pane_settings_popup_rect(
        btn_x: f32,
        btn_y: f32,
        btn_w: f32,
        btn_h: f32,
        menu_w: f32,
        menu_h: f32,
        win_w: f32,
        win_h: f32,
    ) -> (f32, f32, f32, bool) {
        let left = (btn_x + btn_w - menu_w).clamp(6.0, (win_w - menu_w - 6.0).max(6.0));
        let below_top = btn_y + btn_h + 6.0;
        if below_top + menu_h <= win_h - 6.0 {
            (left, menu_w, below_top, true)
        } else {
            let above_top = (btn_y - menu_h - 6.0).max(6.0);
            (left, menu_w, above_top, false)
        }
    }

    pub(in crate::shell) fn render_vertical_splitter(
        &self,
        id: &'static str,
        target: DragTarget,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let width_px = self.theme.metrics.splitter_hairline;
        let rest_bg = to_hsla(ui.split_handle_bg);
        let hover_bg = to_hsla(ui.split_handle_hover_bg);
        let is_dragging = self.drag_target == Some(target);

        div()
            .id(id)
            .w(px(width_px))
            .h_full()
            .flex_shrink_0()
            .bg(if is_dragging { hover_bg } else { rest_bg })
            .hover(move |s| s.bg(hover_bg))
            .cursor_ew_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    this.drag_target = Some(target);
                    cx.notify();
                }),
            )
    }

    pub(in crate::shell) fn render_horizontal_splitter(
        &self,
        id: &'static str,
        target: DragTarget,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let thickness_px = self.theme.metrics.splitter_hairline;
        let rest_bg = to_hsla(ui.split_handle_bg);
        let hover_bg = to_hsla(ui.split_handle_hover_bg);
        let is_dragging = self.drag_target == Some(target);

        div()
            .id(id)
            .w_full()
            .h(px(thickness_px))
            .flex_shrink_0()
            .bg(if is_dragging { hover_bg } else { rest_bg })
            .hover(move |s| s.bg(hover_bg))
            .cursor_ns_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    this.drag_target = Some(target);
                    cx.notify();
                }),
            )
    }

    pub(in crate::shell) fn render_dock_internal_splitter(
        &self,
        zone: DockZone,
        split_idx: usize,
        horizontal_layout: bool,
        first_span: f32,
        second_span: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = &self.theme.ui;
        let thickness_px = self.theme.metrics.splitter_hairline;
        let rest_bg = to_hsla(ui.split_handle_bg);
        let hover_bg = to_hsla(ui.split_handle_hover_bg);
        let is_dragging = matches!(
            self.drag_target,
            Some(DragTarget::DockInternalSplit {
                zone: z,
                split_idx: s,
                ..
            }) if z == zone && s == split_idx
        );
        let id = SharedString::from(format!("dock-split-{zone:?}-{split_idx}"));

        if horizontal_layout {
            div()
                .id(id)
                .w(px(thickness_px))
                .h_full()
                .flex_shrink_0()
                .bg(if is_dragging { hover_bg } else { rest_bg })
                .hover(move |s| s.bg(hover_bg))
                .cursor_ew_resize()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.drag_target = Some(DragTarget::DockInternalSplit {
                            zone,
                            split_idx,
                            start_pos: ev.position.x / px(1.0),
                            first_span,
                            second_span,
                        });
                        cx.notify();
                    }),
                )
                .into_any_element()
        } else {
            div()
                .id(id)
                .w_full()
                .h(px(thickness_px))
                .flex_shrink_0()
                .bg(if is_dragging { hover_bg } else { rest_bg })
                .hover(move |s| s.bg(hover_bg))
                .cursor_ns_resize()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.drag_target = Some(DragTarget::DockInternalSplit {
                            zone,
                            split_idx,
                            start_pos: ev.position.y / px(1.0),
                            first_span,
                            second_span,
                        });
                        cx.notify();
                    }),
                )
                .into_any_element()
        }
    }
}
