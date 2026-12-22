use super::*;

impl Workbench {
    pub(in crate::shell) fn render_footer_sender_panel(
        &self,
        width_px: f32,
        height_px: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_dock_zone_stack(DockZone::Footer, width_px, height_px, true, cx)
    }

    pub(in crate::shell) fn render_left_panel(
        &self,
        body_height: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_dock_zone_stack(
            DockZone::Left,
            self.layout.left_width,
            body_height,
            false,
            cx,
        )
    }

    pub(in crate::shell) fn render_dock_zone_stack(
        &self,
        zone: DockZone,
        zone_w: f32,
        zone_h: f32,
        horizontal_layout: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let ui = &self.theme.ui;
        let splitter_px = self.theme.metrics.splitter_hairline;
        let panes = self.dock_panes.panes(zone);
        let count = panes.len().max(1);
        let total_axis = if horizontal_layout { zone_w } else { zone_h };
        let avail_axis = (total_axis - splitter_px * ((count.saturating_sub(1)) as f32)).max(80.0);
        let spans = DockWorkspacePanes::compute_pane_spans(panes, avail_axis);

        let mut children: Vec<AnyElement> = Vec::with_capacity(count * 2);
        for idx in 0..count {
            let span = spans.get(idx).copied().unwrap_or(avail_axis);
            let (pw, ph) = if horizontal_layout {
                (span, zone_h)
            } else {
                (zone_w, span)
            };
            children.push(
                self.render_dock_pane(zone, idx, pw, ph, cx)
                    .into_any_element(),
            );
            if idx + 1 < count {
                let next_span = spans.get(idx + 1).copied().unwrap_or(span);
                children.push(self.render_dock_internal_splitter(
                    zone,
                    idx,
                    horizontal_layout,
                    span,
                    next_span,
                    cx,
                ));
            }
        }

        let base = div()
            .w(px(zone_w))
            .h(px(zone_h))
            .flex_shrink_0()
            .bg(to_hsla(ui.panel))
            .overflow_hidden()
            .flex();
        let dir_div = if horizontal_layout {
            base.flex_row()
        } else {
            base.flex_col()
        };
        dir_div.children(children)
    }
}

impl Workbench {
    fn drop_panel_tab(
        &mut self,
        drag: &DockPanelDrag,
        target: (DockZone, usize),
        before: Option<DockPanelView>,
        cx: &mut Context<Self>,
    ) {
        if self.lock_state.lock_view.is_some()
            || self.dialog_state.window_dialog.is_some()
            || drag.workspace != self.current_window
        {
            return;
        }
        if self
            .dock_panes
            .move_panel_tab(drag.source, drag.view, target, before)
        {
            self.status_message = i18n_args(
                "Panel moved: {name}",
                &[("name", i18n(self.panel_label(drag.view)))],
            );
            if drag.view == DockPanelView::Monitor {
                self.monitor_activated(cx);
            }
            self.persist_workspaces(cx);
            cx.notify();
        }
    }

    pub(in crate::shell) fn render_dock_pane(
        &self,
        zone: DockZone,
        pane_idx: usize,
        pane_w: f32,
        pane_h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;
        self.pane_split_spans.borrow_mut().insert(
            (zone, pane_idx),
            if zone == DockZone::Footer {
                pane_w
            } else {
                pane_h
            },
        );
        let pane_opt = self.dock_panes.panes(zone).get(pane_idx);
        let open_tabs: Vec<DockPanelView> =
            pane_opt.map(|p| p.open_tabs.clone()).unwrap_or_default();
        let active_view = pane_opt.and_then(DockPaneState::resolved_active);
        let light = self.theme.mode == MetroThemeMode::Light;
        let is_empty = open_tabs.is_empty();
        let is_sender_active = active_view == Some(DockPanelView::Sender);
        let pane_bg = if is_sender_active {
            to_hsla(ui.sender_bg)
        } else {
            to_hsla(ui.panel)
        };
        let settings_open =
            self.active_popover == Some(FloatingPopover::PaneSettings(zone, pane_idx));
        let bounds_map = self.pane_settings_bounds.clone();
        div()
            .id(SharedString::from(format!(
                "dock-focus-{zone:?}-{pane_idx}"
            )))
            .capture_any_mouse_down(cx.listener(move |this, _, window, cx| {
                let focus = active_view
                    .and_then(|view| this.panel_registry.get(view))
                    .map(|plugin| plugin.focus_handle(this, &*cx))
                    .unwrap_or_else(|| this.focus_handle.clone());
                window.focus(&focus, cx);
            }))
            .w(px(pane_w))
            .h(px(pane_h))
            .flex_shrink_0()
            .bg(pane_bg)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                // Unified Metro Pane Header (`ContentPanel.tsx`: `.pane-tabs` + `.pane-actions` `[⚙] [×]`)
                div()
                    .id(SharedString::from(format!(
                        "dock-strip-{zone:?}-{pane_idx}"
                    )))
                    .on_drop(cx.listener(move |this, drag: &DockPanelDrag, _, cx| {
                        cx.stop_propagation();
                        let before = cx.default_global::<DockTabDropTarget>().before;
                        this.drop_panel_tab(drag, (zone, pane_idx), before, cx);
                    }))
                    // The strip's drop listener fires before the tabs' (parents
                    // register first), so it resolves the position itself from
                    // the live feedback below. Tabs overwrite this when the
                    // cursor is over one of them.
                    .on_drag_move::<DockPanelDrag>(move |event, _, cx| {
                        if event.bounds.contains(&event.event.position) {
                            cx.default_global::<DockTabDropTarget>().before = None;
                        }
                    })
                    .h(px(m.pane_title_height))
                    .w_full()
                    .flex_shrink_0()
                    .bg(to_hsla(ui.pane_title_bg))
                    .border_b_1()
                    .border_color(to_hsla(ui.line))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(if is_empty {
                        div()
                            .h_full()
                            .px(px(10.0))
                            .flex()
                            .items_center()
                            .text_size(px(m.ui_font_size))
                            .text_color(to_hsla(ui.faint))
                            .child(i18n("Empty"))
                            .into_any_element()
                    } else {
                        // Where a drop on the right half of tab `i` lands:
                        // before tab `i + 1`, or at the end of the row.
                        let next_views: Vec<Option<DockPanelView>> = open_tabs
                            .iter()
                            .enumerate()
                            .map(|(i, _)| open_tabs.get(i + 1).copied())
                            .collect();
                        div()
                            .flex_1()
                            .h_full()
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .children(open_tabs.into_iter().enumerate().map(|(tab_i, view)| {
                                let next_view = next_views[tab_i];
                                let selected = Some(view) == active_view;
                                let tab_active_bg = if view == DockPanelView::Sender {
                                    to_hsla(ui.sender_bg)
                                } else {
                                    to_hsla(ui.panel)
                                };
                                let tab_id = SharedString::from(format!(
                                    "dock-tab-{zone:?}-{pane_idx}-{tab_i}"
                                ));
                                let close_id = SharedString::from(format!(
                                    "dock-tab-close-{zone:?}-{pane_idx}-{tab_i}"
                                ));
                                let title_str = self.panel_registry.label(view);

                                let drag = DockPanelDrag {
                                    workspace: self.current_window,
                                    source: (zone, pane_idx),
                                    view,
                                    label: title_str.to_owned(),
                                    ui: *ui,
                                    cursor_offset: point(px(0.0), px(0.0)),
                                };
                                div()
                                    .id(tab_id)
                                    .on_drag(drag, |drag: &DockPanelDrag, offset, _, cx| {
                                        cx.default_global::<DockTabDropTarget>().before = None;
                                        let mut preview = drag.clone();
                                        preview.cursor_offset = offset;
                                        cx.new(|_| preview)
                                    })
                                    // Left half of this tab → insert before it;
                                    // right half → insert after it (before the
                                    // next tab, or at the end of the row).
                                    .on_drag_move::<DockPanelDrag>(move |event, _, cx| {
                                        if event.bounds.contains(&event.event.position) {
                                            let mid = event.bounds.origin.x
                                                + event.bounds.size.width / 2.0;
                                            cx.default_global::<DockTabDropTarget>().before =
                                                if event.event.position.x < mid {
                                                    Some(view)
                                                } else {
                                                    next_view
                                                };
                                        }
                                    })
                                    .on_drop(cx.listener(
                                        move |this, drag: &DockPanelDrag, _, cx| {
                                            cx.stop_propagation();
                                            let before =
                                                cx.default_global::<DockTabDropTarget>().before;
                                            this.drop_panel_tab(
                                                drag,
                                                (zone, pane_idx),
                                                before.or(Some(view)),
                                                cx,
                                            );
                                        },
                                    ))
                                    .h_full()
                                    .pl(px(10.0))
                                    .pr(px(if selected { 7.0 } else { 10.0 }))
                                    .bg(if selected {
                                        tab_active_bg
                                    } else {
                                        gpui::transparent_black()
                                    })
                                    .relative()
                                    .border_r_1()
                                    .border_color(to_hsla(ui.line_soft))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let focus = this
                                            .panel_registry
                                            .get(view)
                                            .map(|plugin| plugin.focus_handle(this, &*cx))
                                            .unwrap_or_else(|| this.focus_handle.clone());
                                        window.focus(&focus, cx);
                                        if let Some(p) =
                                            this.dock_panes.panes_mut(zone).get_mut(pane_idx)
                                        {
                                            p.active_tab = Some(view);
                                        }
                                        if view == DockPanelView::Monitor {
                                            this.monitor_activated(cx);
                                        }
                                        cx.notify();
                                    }))
                                    .child(div().w(px(8.0)).h(px(8.0)).bg(to_hsla(if light {
                                        ColorRgba::rgb(0x8a8a86)
                                    } else {
                                        self.panel_registry.swatch(view)
                                    })))
                                    .child(
                                        term_ui::create_tab_title(
                                            title_str,
                                            selected,
                                            to_hsla(ui.ink),
                                            to_hsla(ui.pane_title_ink),
                                            px(m.ui_font_size),
                                        )
                                        .line_height(px(m.pane_title_height - 1.0)),
                                    )
                                    .when(selected, |el| {
                                        el.child(
                                            term_ui::create_tab_close_button(
                                                close_id,
                                                i18n_args(
                                                    "Close {panel} tab",
                                                    &[("panel", self.panel_label(view))],
                                                ),
                                                ui,
                                                16.0,
                                                12.0,
                                            )
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.dock_panes
                                                        .close_tab_in_pane(zone, pane_idx, view);
                                                    this.status_message = i18n_args(
                                                        "{panel} tab closed",
                                                        &[("panel", i18n(view.label()))],
                                                    );
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                    })
                            }))
                            .into_any_element()
                    })
                    .child(
                        div()
                            .pr(px(4.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(with_metro_tooltip(
                                div()
                                    .id(SharedString::from(format!(
                                        "dock-pane-settings-{zone:?}-{pane_idx}"
                                    )))
                                    .relative()
                                    .w(px(23.0))
                                    .h(px(23.0))
                                    .bg(if settings_open {
                                        to_hsla(ui.active)
                                    } else {
                                        gpui::transparent_black()
                                    })
                                    .hover(|s| s.bg(to_hsla(ui.hover)))
                                    .active(|s| s.bg(to_hsla(ui.active)))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let kind = FloatingPopover::PaneSettings(zone, pane_idx);
                                        this.toggle_popover(kind);
                                        this.show_workbench_popup(kind, window, cx);
                                        cx.notify();
                                    }))
                                    .child(
                                        canvas(
                                            move |bounds, _window, _cx| {
                                                bounds_map
                                                    .borrow_mut()
                                                    .insert((zone, pane_idx), bounds);
                                            },
                                            |_bounds, (), _window, _cx| {},
                                        )
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .size_full(),
                                    )
                                    .child(create_icon(
                                        IconName::Settings,
                                        14.5,
                                        if settings_open {
                                            to_hsla(ui.ink)
                                        } else {
                                            to_hsla(ui.muted)
                                        },
                                    )),
                                i18n("Panel options"),
                                ui,
                            ))
                            .child(
                                create_icon_button(
                                    SharedString::from(format!(
                                        "dock-pane-close-{zone:?}-{pane_idx}"
                                    )),
                                    IconName::Close,
                                    14.0,
                                    23.0,
                                    23.0,
                                    to_hsla(ui.muted),
                                    to_hsla(ui.hover),
                                    i18n("Close panel area"),
                                    ui,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.close_popovers();
                                        this.close_dock_pane(zone, pane_idx);
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            )
            .child(match active_view {
                None => self
                    .render_dock_empty_body(zone, pane_idx, cx)
                    .into_any_element(),
                Some(view) => match self.panel_registry.get(view) {
                    Some(plugin) => plugin.render_body(self, cx),
                    None => self
                        .render_dock_empty_body(zone, pane_idx, cx)
                        .into_any_element(),
                },
            })
    }

    pub(in crate::shell) fn render_dock_empty_body(
        &self,
        zone: DockZone,
        pane_idx: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;
        div()
            .flex_1()
            .w_full()
            .p(px(16.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(m.ui_font_size))
                    .text_color(to_hsla(ui.faint))
                    .child(i18n("Empty panel")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(6.0))
                    .children(self.panel_registry.switcher().into_iter().enumerate().map(
                        |(i, plugin)| {
                            let view = plugin.view();
                            with_metro_tooltip(
                                div()
                                    .id(SharedString::from(format!(
                                        "dock-empty-pick-{zone:?}-{pane_idx}-{i}"
                                    )))
                                    .h(px(25.0))
                                    .px(px(10.0))
                                    .border_1()
                                    .border_color(to_hsla(ui.line))
                                    .hover(|s| s.bg(to_hsla(ui.hover)).text_color(to_hsla(ui.ink)))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(px(m.ui_font_size))
                                    .text_color(to_hsla(ui.muted))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_dock_view(zone, pane_idx, view, cx);
                                        cx.notify();
                                    }))
                                    .child(self.panel_registry.label(view)),
                                i18n_args(
                                    "Open {panel} here",
                                    &[("panel", self.panel_label(view))],
                                ),
                                ui,
                            )
                        },
                    )),
            )
    }

    pub(in crate::shell) fn render_right_panel(
        &self,
        upper_h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_dock_zone_stack(DockZone::Right, self.layout.right_width, upper_h, false, cx)
    }
}

/// Live drop-position feedback for dock panel tab drags.
///
/// Parent drop listeners are registered before their children's (paint order),
/// so the pane strip's `on_drop` — not the tab's — is what actually receives
/// the drop over a tab. During the drag every strip and tab publishes where
/// the cursor is via `on_drag_move` (the strip first, then the hovered tab,
/// so the innermost element wins), and the drop handlers read the result back
/// to land the tab before the hovered tab, after it (right half), or at the
/// end of the row.
#[derive(Default)]
pub(crate) struct DockTabDropTarget {
    /// Tab the cursor is currently over, or `None` for "end of this strip".
    pub(crate) before: Option<DockPanelView>,
}

impl gpui::Global for DockTabDropTarget {}
