//! 工作台浮动弹层：打开/关闭逻辑与几何工具（渲染见 `render.rs`）。

mod render;

use super::*;

/// An item of a workspace window's context menu: label, action, enabled, icon.
type WindowMenuItem = (&'static str, usize, bool, Option<IconName>);

/// Detached menu surface anchored at content-relative `x`/`y`. Callers add
/// click-away guards and rows.
fn positioned_menu_panel(
    id: impl Into<gpui::ElementId>,
    ui: &UiTokens,
    x: f32,
    y: f32,
    width: f32,
) -> gpui::Stateful<gpui::Div> {
    term_ui::create_positioned_menu_panel(id, ui, x, y, width)
}

/// Row of the workspace window menu; callers add padding and the click handler.
pub(in crate::shell) fn window_menu_row(
    id: &'static str,
    idx: usize,
    (label, action, enabled, icon): WindowMenuItem,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    create_menu_row((id, action), gpui::transparent_black())
        .gap(px(8.0))
        .text_size(term_ui::ui_text_size(11.5))
        .text_color(to_hsla(if enabled { ui.ink } else { ui.muted }))
        .when(enabled, |el| {
            el.cursor_pointer().hover(|s| s.bg(to_hsla(ui.menu_hover)))
        })
        .child(
            div()
                .w(px(16.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .when_some(icon, |el, icon| {
                    el.child(create_icon(icon, 15.0, to_hsla(ui.muted)))
                }),
        )
        .child(div().flex_1().child(i18n(label)))
        .when(action == 0 && idx < 9, |el| {
            el.child(
                div()
                    .text_color(to_hsla(ui.muted))
                    .child(format!("Ctrl+Shift+{}", idx + 1)),
            )
        })
}

/// The "Split" row of a dock pane's settings menu; callers add the click handler.
pub(in crate::shell) fn pane_split_row(
    id: &'static str,
    can_split: bool,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    create_menu_row(id, gpui::transparent_black())
        .gap(px(8.0))
        .text_size(term_ui::ui_text_size(11.5))
        .text_color(to_hsla(if can_split { ui.ink } else { ui.faint }))
        .when(can_split, |el| {
            el.cursor_pointer().hover(|s| s.bg(to_hsla(ui.menu_hover)))
        })
        .child(create_icon(
            IconName::Layout,
            14.0,
            to_hsla(if can_split { ui.muted } else { ui.faint }),
        ))
        .child(i18n("Split"))
}

impl Workbench {
    /// Split the tab the "more" popover was opened for, after closing the menu.
    fn terminal_more_split(&mut self, vertical: bool, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.terminal_more_target.clone();
        self.close_popovers();
        if let Some(idx) = target.and_then(|id| self.tabs.iter().position(|tab| tab.id == id)) {
            self.activate_terminal_tab(idx, cx);
            self.split_terminal(vertical, window, cx);
        }
    }

    /// Zoom the pane of the tab the "more" popover was opened for.
    fn terminal_more_zoom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.terminal_more_target.clone();
        self.close_popovers();
        if let Some(idx) = target.and_then(|id| self.tabs.iter().position(|tab| tab.id == id)) {
            self.activate_terminal_tab(idx, cx);
            self.run_tmux_command("z", false, false, window, cx);
        }
    }

    /// Close every pane group of the tab the "more" popover was opened for.
    fn terminal_more_close_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self
            .terminal_more_target
            .as_ref()
            .and_then(|id| self.terminal_split.as_ref().and_then(|tree| tree.group(id)))
            .unwrap_or_default();
        self.request_close_tabs(ids, window, cx);
    }

    pub(in crate::shell) fn terminal_is_split(&self) -> bool {
        self.terminal_split
            .as_ref()
            .is_some_and(|tree| tree.leaf_count() > 1)
    }

    /// Rows of the terminal "more" menu: action, icon, label, shortcut. The
    /// close actions (2 and 4) follow a separator.
    pub(in crate::shell) fn terminal_more_items(
        &self,
    ) -> Vec<(usize, Option<IconName>, &'static str, &'static str)> {
        let mut rows = vec![
            (
                0,
                Some(IconName::SplitRow),
                "Split Left / Right",
                "Ctrl+B %",
            ),
            (
                1,
                Some(IconName::SplitColumn),
                "Split Top / Bottom",
                "Ctrl+B \"",
            ),
        ];
        if self.terminal_is_split() {
            rows.push((3, None, "Zoom Pane", "Ctrl+B z"));
            rows.push((4, None, "Close Pane", "Ctrl+B x"));
        } else {
            rows.push((2, None, "Close all tabs", ""));
        }
        rows
    }

    pub(in crate::shell) fn run_terminal_more_action(
        &mut self,
        action: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            0 | 1 => self.terminal_more_split(action == 1, window, cx),
            3 => self.terminal_more_zoom(window, cx),
            _ => self.terminal_more_close_pane(window, cx),
        }
    }

    pub(in crate::shell) fn window_menu_items(&self, idx: usize) -> [WindowMenuItem; 6] {
        [
            (
                "Show Window",
                0,
                idx != self.current_window,
                Some(IconName::Layout),
            ),
            ("Rename Window…", 1, true, Some(IconName::Rename)),
            ("Move left", 2, idx > 0, None),
            ("Move right", 3, idx + 1 < self.windows.len(), None),
            ("New Window", 4, true, Some(IconName::Plus)),
            (
                "Close Window",
                5,
                self.windows.len() > 1,
                Some(IconName::Close),
            ),
        ]
    }

    pub(in crate::shell) fn run_window_menu_action(
        &mut self,
        idx: usize,
        action: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            0 => self.switch_window(idx, window, cx),
            1 => self.ask_window_dialog(WindowDialog::Rename(idx), window, cx),
            2 => self.move_window(idx, -1, cx),
            3 => self.move_window(idx, 1, cx),
            4 => self.new_window(window, cx),
            5 => self.ask_window_dialog(WindowDialog::Close(idx), window, cx),
            _ => {}
        }
    }

    /// Whether a dock pane is wide enough for both halves of a split to stay
    /// large enough to render and resize (the dock resize threshold).
    pub(in crate::shell) fn can_split_pane(&self, zone: DockZone, pane_idx: usize) -> bool {
        let minimum = 2.0 * 85.0 + self.theme.metrics.splitter_hairline;
        self.pane_split_spans
            .borrow()
            .get(&(zone, pane_idx))
            .is_some_and(|span| *span >= minimum)
    }

    pub(in crate::shell) fn split_pane_from_menu(
        &mut self,
        zone: DockZone,
        pane_idx: usize,
        cx: &mut Context<Self>,
    ) {
        self.close_popovers();
        if self.can_split_pane(zone, pane_idx) && self.dock_panes.split_pane(zone, pane_idx) {
            self.status_message = "Panel split".into();
            self.persist_workspaces(cx);
        } else {
            self.status_message = "Not enough space to split the panel".into();
        }
        cx.notify();
    }

    /// Panel views open as tabs in a dock pane.
    pub(in crate::shell) fn pane_open_tabs(
        &self,
        zone: DockZone,
        pane_idx: usize,
    ) -> Vec<DockPanelView> {
        self.dock_panes
            .panes(zone)
            .get(pane_idx)
            .map(|pane| pane.open_tabs.clone())
            .unwrap_or_default()
    }

    /// Open supported workbench menus in an independent native window. The parent overlay remains
    /// as a click-away target and as a fallback if the platform cannot create a popup.
    pub(in crate::shell) fn show_workbench_popup(
        &mut self,
        kind: FloatingPopover,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_popover != Some(kind) {
            return;
        }
        let (anchor, width, height, gap) = match kind {
            FloatingPopover::SenderTarget => (
                self.sender_panel.read(&*cx).target_bounds(),
                None,
                create_select_menu_height_at_scale(
                    term_sender::SenderTargetMode::ALL.len(),
                    window.scale_factor(),
                ),
                METRO_SELECT_GAP,
            ),
            FloatingPopover::MonitorInterval => (
                self.monitor_panel.read(&*cx).interval_bounds(),
                None,
                create_select_menu_height_at_scale(3, window.scale_factor()),
                METRO_SELECT_GAP,
            ),
            FloatingPopover::MonitorProcessContext => {
                let pos = self.monitor_panel.read(&*cx).process_pos();
                (
                    Some(Bounds::new(
                        point(px(pos.0), px(pos.1)),
                        size(px(1.0), px(1.0)),
                    )),
                    Some(px(260.0)),
                    popup_menu_height_at_scale(5, 1, window.scale_factor()),
                    0.0,
                )
            }
            FloatingPopover::ExplorerContext => {
                let panel = self.explorer_panel.read(&*cx);
                let pos = panel.context_pos();
                (
                    Some(Bounds::new(
                        point(px(pos.0), px(pos.1)),
                        size(px(1.0), px(1.0)),
                    )),
                    Some(px(196.0)),
                    match panel.context_target() {
                        Some(ExplorerTarget::Folder(_)) => {
                            popup_menu_height_at_scale(5, 1, window.scale_factor())
                        }
                        Some(ExplorerTarget::Profile(_)) => {
                            popup_menu_height_at_scale(6, 2, window.scale_factor())
                        }
                        None => return,
                    },
                    0.0,
                )
            }
            FloatingPopover::TerminalTextContext => (
                Some(Bounds::new(
                    point(
                        px(self.terminal_context_pos.0),
                        px(self.terminal_context_pos.1),
                    ),
                    size(px(1.0), px(1.0)),
                )),
                Some(px(terminal_text_context_width(window))),
                popup_menu_height_at_scale(
                    terminal_text_context_rows(true, true).len(),
                    terminal_text_context_rows(true, true)
                        .iter()
                        .filter(|row| row.separator_before)
                        .count(),
                    window.scale_factor(),
                ),
                0.0,
            ),
            FloatingPopover::TerminalTabContext => (
                Some(Bounds::new(
                    point(
                        px(self.terminal_context_pos.0),
                        px(self.terminal_context_pos.1),
                    ),
                    size(px(1.0), px(1.0)),
                )),
                Some(px(260.0)),
                popup_menu_height_at_scale(10, 3, window.scale_factor()),
                0.0,
            ),
            FloatingPopover::WindowMenu(_) => (
                Some(Bounds::new(
                    point(
                        px(self.menu_state.window_menu_x),
                        px(self.menu_state.window_menu_y),
                    ),
                    size(px(1.0), px(1.0)),
                )),
                Some(px(220.0)),
                popup_menu_height_at_scale(6, 2, window.scale_factor()),
                0.0,
            ),
            FloatingPopover::TerminalMore => (
                self.terminal_more_anchor,
                Some(px(244.0)),
                popup_menu_height_at_scale(
                    if self
                        .terminal_split
                        .as_ref()
                        .is_some_and(|tree| tree.leaf_count() > 1)
                    {
                        4
                    } else {
                        3
                    },
                    1,
                    window.scale_factor(),
                ),
                METRO_SELECT_GAP,
            ),
            FloatingPopover::FilerMore => {
                // Size the menu from the items the active transport offers.
                let rows = self.filer_more_menu_rows(&*cx);
                let separators = rows.iter().filter(|row| row.separator_before).count();
                (
                    self.files_panel.read(&*cx).more_bounds(),
                    Some(px(FILER_MENU_WIDTH)),
                    popup_menu_height_at_scale(rows.len(), separators, window.scale_factor()),
                    METRO_SELECT_GAP,
                )
            }
            FloatingPopover::PaneSettings(zone, index) => (
                self.pane_settings_bounds
                    .borrow()
                    .get(&(zone, index))
                    .copied(),
                Some(px(164.0)),
                popup_menu_height_at_scale(
                    1 + self.panel_registry.switcher().len(),
                    1,
                    window.scale_factor(),
                ),
                METRO_SELECT_GAP,
            ),
            FloatingPopover::FilerRowContext => {
                let rows = self.files_row_context_menu_rows(&*cx);
                let separators = rows.iter().filter(|row| row.separator_before).count();
                let pos = self.files_panel.read(&*cx).row_context_pos();
                (
                    Some(Bounds::new(
                        point(px(pos.0), px(pos.1)),
                        size(px(1.0), px(1.0)),
                    )),
                    Some(px(FILER_MENU_WIDTH)),
                    popup_menu_height_at_scale(rows.len(), separators, window.scale_factor()),
                    0.0,
                )
            }
            FloatingPopover::SessionListContext => {
                let pos = self.session_panel.read(&*cx).context_pos();
                (
                    Some(Bounds::new(
                        point(px(pos.0), px(pos.1)),
                        size(px(1.0), px(1.0)),
                    )),
                    Some(px(220.0)),
                    popup_menu_height_at_scale(4, 1, window.scale_factor()),
                    0.0,
                )
            }
            FloatingPopover::FilerBlankContext => {
                let rows = self.filer_more_menu_rows(&*cx);
                let separators = rows.iter().filter(|row| row.separator_before).count();
                let pos = self.files_panel.read(&*cx).blank_context_pos();
                (
                    Some(Bounds::new(
                        point(px(pos.0), px(pos.1)),
                        size(px(1.0), px(1.0)),
                    )),
                    Some(px(FILER_MENU_WIDTH)),
                    popup_menu_height_at_scale(rows.len(), separators, window.scale_factor()),
                    0.0,
                )
            }
        };
        let Some(mut anchor) = anchor else {
            return;
        };
        let parent_handle = window.window_handle();
        let Some(workbench_window) = parent_handle.downcast::<Workbench>() else {
            return;
        };
        let at_point = is_context_popup(kind);
        let align_right = matches!(
            kind,
            FloatingPopover::PaneSettings(..)
                | FloatingPopover::TerminalMore
                | FloatingPopover::FilerMore
        );
        let mut height = px(height);
        let mut width = width.unwrap_or(anchor.size.width);
        let mut origin = native_popup_origin(window.bounds().origin, anchor, gap, at_point);
        if kind == FloatingPopover::TerminalTextContext
            && let Some(display) = window.display(cx)
        {
            // Keep the full menu surface (including its shadow) inside the
            // usable work area so system panels never cover menu actions; on
            // short displays the panel scrolls instead of hiding lower actions.
            let screen = display.visible_bounds();
            let inset = px(term_ui::METRO_COMPACT_SHADOW_INSET);
            width = width.min((screen.size.width - inset * 2.0).max(px(1.0)));
            height = height.min((screen.size.height - inset * 2.0).max(px(1.0)));
            let left = screen.origin.x + inset;
            let top = screen.origin.y + inset;
            let right = (screen.origin.x + screen.size.width - inset - width).max(left);
            let bottom = (screen.origin.y + screen.size.height - inset - height).max(top);
            origin.x = origin.x.clamp(left, right);
            origin.y = origin.y.clamp(top, bottom);
            anchor.origin = origin - window.bounds().origin;
        }
        if align_right {
            origin.x += anchor.size.width - width;
        }
        let mut select_opens_below = true;
        if matches!(
            kind,
            FloatingPopover::SenderTarget | FloatingPopover::MonitorInterval
        ) && let Some(screen) = window.display(cx).map(|display| display.visible_bounds())
        {
            let (_, _, top, actual, below) = create_select_popup_rect_fit(
                f32::from(origin.x - screen.origin.x),
                f32::from(window.bounds().origin.y + anchor.origin.y - screen.origin.y),
                f32::from(width),
                f32::from(anchor.size.height),
                f32::from(height),
                f32::from(screen.size.height),
            );
            origin.y = screen.origin.y + px(top);
            height = px(actual);
            select_opens_below = below;
        }
        let surface_bounds = clamp_popup_to_work_area(
            window,
            cx,
            if at_point {
                shadowed_popup_bounds_scaled(origin, size(width, height), window.scale_factor())
            } else {
                Bounds::new(origin, size(width, height))
            },
        );
        let generation = self.menu_state.menu_anim_seq;
        let wb = cx.entity();
        cx.defer(move |app| {
            if wb.read(app).active_popover != Some(kind)
                || wb.read(app).menu_state.menu_anim_seq != generation
            {
                return;
            }
            use gpui::popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions};
            let options = |kind| {
                workbench_popup_options(
                    surface_bounds,
                    kind,
                    if at_point {
                        WindowBackgroundAppearance::Transparent
                    } else {
                        WindowBackgroundAppearance::Opaque
                    },
                )
            };
            let anchored = WindowKind::AnchoredPopup(PopupOptions {
                parent: parent_handle,
                anchor_rect: anchor,
                anchor: if at_point {
                    PopupAnchor::TopLeft
                } else if align_right {
                    PopupAnchor::BottomRight
                } else if !select_opens_below {
                    PopupAnchor::TopLeft
                } else {
                    PopupAnchor::BottomLeft
                },
                gravity: if align_right {
                    PopupGravity::BottomLeft
                } else if !select_opens_below {
                    PopupGravity::TopRight
                } else {
                    PopupGravity::BottomRight
                },
                constraint_adjustment: PopupConstraintAdjustment::empty(),
                offset: if at_point {
                    let inset = px(term_ui::METRO_COMPACT_SHADOW_INSET);
                    point(-inset, -inset)
                } else {
                    point(px(0.0), px(if select_opens_below { gap } else { -gap }))
                },
                grab: false,
            });
            let open = |app: &mut App, opts| {
                let parent = wb.clone();
                app.open_window(opts, move |_, pcx| {
                    pcx.new(|cx| {
                        cx.observe(&parent, |_, _, cx| cx.notify()).detach();
                        WorkbenchNativePopupWindow {
                            workbench: parent.downgrade(),
                            parent_window: workbench_window,
                            kind,
                            generation,
                            select_scroll: SelectScrollState::default(),
                        }
                    })
                })
            };
            if open(app, options(anchored)).is_ok() || open(app, options(WindowKind::PopUp)).is_ok()
            {
                wb.update(app, |wb, cx| {
                    wb.native_workbench_popup_open = true;
                    cx.notify();
                });
            }
        });
    }
}

impl Workbench {
    pub(in crate::shell) fn close_popovers(&mut self) {
        self.native_workbench_popup_open = false;
        self.menu_state.open_menu = None;
        self.menu_state.open_submenu = None;
        self.menu_state.hovered_menu_code = None;
        self.active_popover = None;
    }

    pub(in crate::shell) fn has_open_popover(&self) -> bool {
        self.menu_state.open_menu.is_some() || self.active_popover.is_some()
    }
}

/// Keep the in-window terminal menu reachable when the native popup cannot open.
pub(in crate::shell) fn terminal_fallback_menu_origin(
    anchor: (f32, f32),
    content_origin: (f32, f32),
    content_size: (f32, f32),
    requested_width: f32,
) -> (f32, f32) {
    let width = requested_width.min(content_size.0.max(0.0));
    let height = terminal_text_context_height().min(content_size.1.max(0.0));
    (
        (anchor.0 - content_origin.0).clamp(0.0, (content_size.0 - width).max(0.0)),
        (anchor.1 - content_origin.1).clamp(0.0, (content_size.1 - height).max(0.0)),
    )
}

// All workbench popups share these window flags; the background differs for
// context menus with shadow margins versus ordinary dropdowns.
pub(in crate::shell) fn workbench_popup_options(
    bounds: Bounds<Pixels>,
    kind: WindowKind,
    background: WindowBackgroundAppearance,
) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        kind,
        focus: false,
        show: true,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: background,
        ..Default::default()
    }
}

// Position relative to the trigger without constraining against the parent window or display.
pub(in crate::shell) fn native_popup_origin(
    parent: gpui::Point<Pixels>,
    anchor: Bounds<Pixels>,
    gap: f32,
    at_point: bool,
) -> gpui::Point<Pixels> {
    parent
        + point(
            anchor.origin.x,
            anchor.origin.y
                + if at_point {
                    px(0.0)
                } else {
                    anchor.size.height + px(gap)
                },
        )
}

// The transparent window is larger than its visible panel; expanding around the
// panel preserves its screen-space origin rather than displacing a context click.
pub(in crate::shell) fn shadowed_popup_bounds(
    origin: gpui::Point<Pixels>,
    panel_size: gpui::Size<Pixels>,
) -> Bounds<Pixels> {
    let inset = px(term_ui::METRO_COMPACT_SHADOW_INSET);
    Bounds::new(
        origin - point(inset, inset),
        size(
            panel_size.width + 2.0 * inset,
            panel_size.height + 2.0 * inset,
        ),
    )
}

// GPUI rounds each shadow inset independently. Allocate the same rounded
// device-pixel height rather than rounding the two insets as one length.
pub(in crate::shell) fn shadowed_popup_bounds_scaled(
    origin: gpui::Point<Pixels>,
    panel_size: gpui::Size<Pixels>,
    scale: f32,
) -> Bounds<Pixels> {
    let mut bounds = shadowed_popup_bounds(origin, panel_size);
    let inset = term_ui::METRO_COMPACT_SHADOW_INSET;
    let rounded = (inset * scale - 0.5).ceil() / scale;
    bounds.size.height += px(2.0 * (rounded - inset));
    bounds
}

pub(in crate::shell) fn submenu_shadowed_popup_bounds_scaled(
    parent_origin: gpui::Point<Pixels>,
    anchor: Bounds<Pixels>,
    panel_size: gpui::Size<Pixels>,
    scale: f32,
) -> Bounds<Pixels> {
    let mut bounds = submenu_shadowed_popup_bounds(parent_origin, anchor, panel_size);
    let inset = term_ui::METRO_COMPACT_SHADOW_INSET;
    let rounded = (inset * scale - 0.5).ceil() / scale;
    bounds.size.height += px(2.0 * (rounded - inset));
    bounds
}

// The submenu surface starts at the parent row's right edge. Its left inset
// both exposes the fade and leaves the parent row available for hover input.
pub(in crate::shell) fn submenu_shadowed_popup_bounds(
    parent_origin: gpui::Point<Pixels>,
    anchor: Bounds<Pixels>,
    panel_size: gpui::Size<Pixels>,
) -> Bounds<Pixels> {
    let inset = px(term_ui::METRO_COMPACT_SHADOW_INSET);
    Bounds::new(
        parent_origin
            + point(
                anchor.origin.x + anchor.size.width,
                anchor.origin.y - px(MENU_SUBMENU_RAISE) - inset,
            ),
        size(
            panel_size.width + 2.0 * inset,
            panel_size.height + 2.0 * inset,
        ),
    )
}

pub(in crate::shell) fn is_context_popup(kind: FloatingPopover) -> bool {
    matches!(
        kind,
        FloatingPopover::ExplorerContext
            | FloatingPopover::TerminalTabContext
            | FloatingPopover::SessionListContext
            | FloatingPopover::TerminalTextContext
            | FloatingPopover::FilerRowContext
            | FloatingPopover::FilerBlankContext
            | FloatingPopover::MonitorProcessContext
            | FloatingPopover::WindowMenu(_)
    )
}

// Shadow margins are part of the native surface. Clicking them dismisses the
// menu rather than leaving an invisible dead strip around it.
pub(in crate::shell) fn compact_shadow_hit(
    position: gpui::Point<Pixels>,
    surface: gpui::Size<Pixels>,
) -> bool {
    let inset = px(term_ui::METRO_COMPACT_SHADOW_INSET);
    position.x < inset
        || position.y < inset
        || position.x >= surface.width - inset
        || position.y >= surface.height - inset
}

pub(in crate::shell) fn dismiss_compact_shadow_click(
    parent: WindowHandle<Workbench>,
    generation: u64,
) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    move |event, window, cx| {
        if !compact_shadow_hit(event.position, window.viewport_size()) {
            return;
        }
        cx.stop_propagation();
        cx.defer(move |app| {
            let _ = parent.update(app, |wb, _, cx| {
                if wb.menu_state.menu_anim_seq == generation {
                    wb.close_popovers();
                    cx.notify();
                }
            });
        });
    }
}

#[cfg(test)]
mod terminal_fallback_position_tests {
    use super::*;

    #[test]
    fn keeps_menu_inside_content_and_handles_tiny_windows() {
        assert_eq!(
            terminal_fallback_menu_origin((50.0, 80.0), (10.0, 10.0), (800.0, 600.0), 240.0),
            (40.0, 70.0_f32.min(600.0 - terminal_text_context_height()))
        );
        assert_eq!(
            terminal_fallback_menu_origin((790.0, 100.0), (0.0, 0.0), (800.0, 600.0), 360.0),
            (440.0, 100.0_f32.min(600.0 - terminal_text_context_height()))
        );
        assert_eq!(
            terminal_fallback_menu_origin((790.0, 590.0), (0.0, 0.0), (800.0, 600.0), 240.0),
            (560.0, 600.0 - terminal_text_context_height())
        );
        assert_eq!(
            terminal_fallback_menu_origin((200.0, 100.0), (0.0, 0.0), (100.0, 80.0), 240.0),
            (0.0, 0.0)
        );
        assert_eq!(
            terminal_fallback_menu_origin((-10.0, -10.0), (0.0, 0.0), (800.0, 600.0), 240.0),
            (0.0, 0.0)
        );
    }
}
