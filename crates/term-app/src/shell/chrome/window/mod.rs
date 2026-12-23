//! 窗口外壳、窗口边框与尺寸调整（含各原生弹出窗口渲染，见 `popup.rs`）。

mod popup;

use super::*;

/// Run `action` on the parent workbench after this native popup's click. The
/// popup window is being torn down, so the mutation must be deferred, and it is
/// dropped if another popover replaced this one in the meantime.
fn defer_popover_action(
    parent: WindowHandle<Workbench>,
    generation: u64,
    kind: FloatingPopover,
    action: impl FnOnce(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> impl FnOnce(&mut App) + 'static {
    move |app| {
        let _ = parent.update(app, |wb, window, cx| {
            if wb.active_popover == Some(kind) && wb.menu_state.menu_anim_seq == generation {
                action(wb, window, cx);
            }
        });
    }
}

/// Run a Files panel action after this native popup's click. The panel action
/// runs outside the Workbench update lease so its host callbacks can read and
/// update the Workbench.
fn defer_filer_panel_action(
    parent: WindowHandle<Workbench>,
    generation: u64,
    kind: FloatingPopover,
    panel: Entity<term_files::Panel>,
    action: impl FnOnce(&mut term_files::Panel, &mut Window, &mut Context<term_files::Panel>) + 'static,
) -> impl FnOnce(&mut App) + 'static {
    move |app| {
        let _ = parent.update(app, |wb, window, cx| {
            if wb.active_popover == Some(kind) && wb.menu_state.menu_anim_seq == generation {
                window.defer(cx, move |window, app| {
                    panel.update(app, |panel, pcx| action(panel, window, pcx));
                });
            }
        });
    }
}

/// Full-surface menu panel inside a detached native popup window.
fn native_menu_panel(
    id: impl Into<gpui::ElementId>,
    ui: &UiTokens,
    window: &Window,
) -> gpui::Stateful<gpui::Div> {
    term_ui::create_native_menu_panel(id, ui, Workbench::ui_font_family(window))
}

impl Workbench {
    /// Every live tab: the active workspace's tabs followed by suspended windows'.
    pub(in crate::shell) fn all_tabs(&self) -> impl Iterator<Item = &TerminalTabEntry> {
        self.tabs.iter().chain(
            self.windows
                .iter()
                .filter_map(|w| w.state.as_ref())
                .flat_map(|s| s.tabs.iter()),
        )
    }

    /// Unified floating menu drop shadow matching `MetroTerm/src/styles/colors.css` (`--menu-shadow`).
    pub(in crate::shell) fn floating_menu_shadows(ui: &UiTokens) -> Vec<BoxShadow> {
        term_ui::create_floating_menu_shadows(ui)
    }

    /// Soft, continuous window shadow with a visible contact edge and a smooth
    /// fade. Its opacity is independent of the much lighter menu shadow token.
    /// GPUI's blur raster reaches roughly three blur radii plus the offset, so
    /// the radius is kept small enough that the tail fades to fully transparent
    /// inside the transparent margin instead of being clipped at the window
    /// edge. The margin itself stays the edge-resize hit area on Linux.
    /// The centered Exit confirmation dialog layer, or `None` while hidden.
    pub(in crate::shell) fn exit_dialog_overlay(
        &self,
        focus: CaretFocus,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        (matches!(self.dialog_state.window_dialog, Some(WindowDialog::Exit))
            && !self.dialog_state.native_confirmation_open)
            .then(|| {
                self.render_window_dialog(WindowDialog::Exit, focus, cx)
                    .into_any_element()
            })
    }

    /// macOS-style crisp 1px outer window perimeter border (adapts to the
    /// theme), drawn only while custom decorations are active and the window
    /// is neither maximized nor fullscreen.
    pub(in crate::shell) fn window_border_overlay(
        &self,
        window: &gpui::Window,
    ) -> Option<gpui::Div> {
        (!self.native_decorations_active && !window.is_maximized() && !window.is_fullscreen()).then(
            || {
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .border_1()
                    .border_color(to_hsla(self.theme.ui.window_border))
            },
        )
    }

    /// Unpadded window root: the inset panel sits inside the padding while
    /// sibling layers (e.g. resize handles) measure from the real window edge
    /// so their corners cover the transparent shadow margin too.
    pub(in crate::shell) fn window_root_with_inset(
        content: impl gpui::IntoElement,
        left: f32,
        right: f32,
        top: f32,
        bottom: f32,
        ui: &UiTokens,
    ) -> gpui::Div {
        div().relative().size_full().child(Self::window_inset_panel(
            content, left, right, top, bottom, ui,
        ))
    }

    /// Inset panel inside the window padding: transparent root carrying the
    /// window-shadow margins with the shadowed content panel inside.
    pub(in crate::shell) fn window_inset_panel(
        content: impl gpui::IntoElement,
        left: f32,
        right: f32,
        top: f32,
        bottom: f32,
        ui: &UiTokens,
    ) -> gpui::Div {
        div()
            .size_full()
            .bg(gpui::transparent_black())
            .pl(px(left))
            .pr(px(right))
            .pt(px(top))
            .pb(px(bottom))
            .child(
                div()
                    .size_full()
                    .when(left + right + top + bottom > 0.0, |el| {
                        el.shadow(Self::window_shadows(ui))
                    })
                    .child(content),
            )
    }

    pub(in crate::shell) fn window_shadows(ui: &UiTokens) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: to_hsla(ui.menu_shadow.with_alpha(118)),
            // No directional offset: the glow must be even on all four edges.
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(3.0),
            spread_radius: px(0.0),
            inset: false,
        }]
    }

    pub(in crate::shell) fn render_window_chrome(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;
        let active_title = self
            .tabs
            .get(self.active_tab_idx)
            .map(|t| format!("{} — {}", t.title, t.profile.host))
            .unwrap_or_else(|| "MetroTerm — localhost".to_owned());
        let is_maximized = window.is_maximized();
        let light_theme = self.layout.theme_mode == MetroThemeMode::Light;
        let control_hover = if light_theme { ui.active } else { ui.hover };

        div()
            .h(px(m.window_chrome_height))
            .w_full()
            .flex_shrink_0()
            .bg(to_hsla(ui.chrome_2))
            .border_b_1()
            .border_color(to_hsla(ui.window_chrome_line))
            .flex()
            .items_center()
            .justify_between()
            .child(
                // Empty left balancer (`<div className="app-mark" />` in MetroTerm — no About icon), draggable on CSD
                div()
                    .id("win-left-drag")
                    .window_control_area(WindowControlArea::Drag)
                    .w(px(114.0))
                    .h_full()
                    .on_mouse_down(MouseButton::Left, |ev: &MouseDownEvent, window, _| {
                        if ev.click_count == 2 {
                            window.zoom_window();
                        } else {
                            window.start_window_move();
                        }
                    }),
            )
            .child(
                // Centered `<session> — <host>` title matching image-1.png (`bash — localhost`), draggable on CSD
                div()
                    .id("win-title-drag")
                    .window_control_area(WindowControlArea::Drag)
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(term_ui::ui_text_size(12.0))
                    .text_color(to_hsla(ui.window_name_ink))
                    .on_mouse_down(MouseButton::Left, |ev: &MouseDownEvent, window, _| {
                        if ev.click_count == 2 {
                            window.zoom_window();
                        } else {
                            window.start_window_move();
                        }
                    })
                    .child(active_title),
            )
            .child(
                // Right Metro Window Controls
                div()
                    .w(px(114.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                        create_icon_button(
                            "win-min",
                            IconName::Minimize,
                            14.0,
                            38.0,
                            (m.window_chrome_height - 1.0).max(0.0),
                            to_hsla(ui.window_chrome_ink),
                            to_hsla(control_hover),
                            i18n("Minimize"),
                            ui,
                        )
                        .on_click(|_, window, _| window.minimize_window()),
                    )
                    .child(
                        create_icon_button(
                            "win-max",
                            if is_maximized {
                                IconName::Restore
                            } else {
                                IconName::Maximize
                            },
                            14.0,
                            38.0,
                            (m.window_chrome_height - 1.0).max(0.0),
                            to_hsla(ui.window_chrome_ink),
                            to_hsla(control_hover),
                            i18n(if is_maximized { "Restore" } else { "Maximize" }),
                            ui,
                        )
                        .on_click(|_, window, _| window.zoom_window()),
                    )
                    .child(with_metro_tooltip(
                        create_window_close_button("win-close", 38.0, ui, light_theme).on_click(
                            cx.listener(|this, _, window, cx| this.request_exit(window, cx)),
                        ),
                        i18n("Close window"),
                        ui,
                    )),
            )
    }
}

pub(in crate::shell) fn dialog_select_popup_row_count(
    kind: DialogSelectPopup,
    folder_count: usize,
    shell_count: usize,
    font_count: usize,
    ssh_count: usize,
) -> usize {
    match kind {
        DialogSelectPopup::Folder => folder_count,
        DialogSelectPopup::Shell => shell_count + 1,
        DialogSelectPopup::Term => TERM_CHOICES.len() + 1,
        DialogSelectPopup::LogLevel => LogLevel::ALL.len(),
        DialogSelectPopup::AgentSound => crate::shell::agent::AgentSound::SELECTABLE.len(),
        DialogSelectPopup::TerminalColors => 2,
        DialogSelectPopup::TerminalFont | DialogSelectPopup::UiFont => font_count + 1,
        DialogSelectPopup::TunnelSession => ssh_count,
        DialogSelectPopup::AuthMethod => 5,
        DialogSelectPopup::ProxyKind => 5,
        DialogSelectPopup::JumpProfile => ssh_count,
        DialogSelectPopup::JumpAuth => SshAuthPreference::ALL.len(),
    }
}

impl Workbench {
    pub(in crate::shell) fn resize_edge_enabled(edge: ResizeEdge, tiling: Tiling) -> bool {
        match edge {
            ResizeEdge::Top => !tiling.top,
            ResizeEdge::TopRight => !tiling.top && !tiling.right,
            ResizeEdge::Right => !tiling.right,
            ResizeEdge::BottomRight => !tiling.bottom && !tiling.right,
            ResizeEdge::Bottom => !tiling.bottom,
            ResizeEdge::BottomLeft => !tiling.bottom && !tiling.left,
            ResizeEdge::Left => !tiling.left,
            ResizeEdge::TopLeft => !tiling.top && !tiling.left,
        }
    }

    pub(in crate::shell) fn resize_edge_cursor(edge: ResizeEdge) -> CursorStyle {
        match edge {
            ResizeEdge::Top if cfg!(target_os = "linux") => CursorStyle::ResizeUp,
            ResizeEdge::Bottom if cfg!(target_os = "linux") => CursorStyle::ResizeDown,
            ResizeEdge::Left if cfg!(target_os = "linux") => CursorStyle::ResizeLeft,
            ResizeEdge::Right if cfg!(target_os = "linux") => CursorStyle::ResizeRight,
            ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
            ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
            ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
            ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
        }
    }

    /// Edge/corner resize handles for client-decorated windows. The handle
    /// layer is attached to the unpadded window root, so its absolute offsets
    /// are measured from the real window edge (including the transparent shadow
    /// margin). Each band is widened by the margin on its side so the whole
    /// margin is draggable, and the corners use the diagonal resize cursor.
    pub(in crate::shell) fn render_client_window_resize_handles(
        &self,
        window: &Window,
        show_panels: bool,
    ) -> Option<AnyElement> {
        if window.is_maximized() || window.is_fullscreen() {
            return None;
        }
        let Decorations::Client { tiling } = window.window_decorations() else {
            return None;
        };

        let edge_px = 4.0_f32;
        // Keep the original 10px corner drag size. The corner handle is still
        // offset by the shadow margin so the transparent margin next to a
        // corner stays draggable, matching the edge bands.
        let corner_px = 10.0_f32;
        let margin = WINDOW_SHADOW_INSET;
        let side = |tiled: bool| if tiled { 0.0 } else { margin };
        let left_i = side(tiling.left);
        let right_i = side(tiling.right);
        let top_i = side(tiling.top);
        let bottom_i = side(tiling.bottom);

        // Bands cover the transparent margin plus a few pixels of the panel edge.
        let left_w = px(left_i
            + if show_panels && !self.layout.left_panel_visible {
                1.5
            } else {
                edge_px
            });
        let right_w = px(right_i
            + if show_panels && !self.layout.right_panel_visible {
                1.5
            } else {
                edge_px
            });
        let top_h = px(top_i + edge_px);
        let bottom_h = px(bottom_i + edge_px);
        let corner_lw = px(left_i + corner_px);
        let corner_rw = px(right_i + corner_px);
        let corner_th = px(top_i + corner_px);
        let corner_bh = px(bottom_i + corner_px);

        let handle = |id: &'static str, edge: ResizeEdge| {
            div()
                .id(id)
                .absolute()
                .occlude()
                .cursor(Self::resize_edge_cursor(edge))
                .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                    window.start_window_resize(edge);
                    cx.stop_propagation();
                })
        };

        Some(
            div()
                .id("client-window-resize-handles")
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .when(Self::resize_edge_enabled(ResizeEdge::Top, tiling), |h| {
                    h.child(
                        handle("client-window-resize-top", ResizeEdge::Top)
                            .top_0()
                            .left(px(left_i + corner_px))
                            .right(px(right_i + corner_px))
                            .h(top_h),
                    )
                })
                .when(Self::resize_edge_enabled(ResizeEdge::Bottom, tiling), |h| {
                    h.child(
                        handle("client-window-resize-bottom", ResizeEdge::Bottom)
                            .bottom_0()
                            .left(px(left_i + corner_px))
                            .right(px(right_i + corner_px))
                            .h(bottom_h),
                    )
                })
                .when(Self::resize_edge_enabled(ResizeEdge::Left, tiling), |h| {
                    h.child(
                        handle("client-window-resize-left", ResizeEdge::Left)
                            .top(px(top_i + corner_px))
                            .bottom(px(bottom_i + corner_px))
                            .left_0()
                            .w(left_w),
                    )
                })
                .when(Self::resize_edge_enabled(ResizeEdge::Right, tiling), |h| {
                    h.child(
                        handle("client-window-resize-right", ResizeEdge::Right)
                            .top(px(top_i + corner_px))
                            .bottom(px(bottom_i + corner_px))
                            .right_0()
                            .w(right_w),
                    )
                })
                .when(
                    Self::resize_edge_enabled(ResizeEdge::TopLeft, tiling),
                    |h| {
                        h.child(
                            handle("client-window-resize-top-left", ResizeEdge::TopLeft)
                                .top_0()
                                .left_0()
                                .w(corner_lw)
                                .h(corner_th),
                        )
                    },
                )
                .when(
                    Self::resize_edge_enabled(ResizeEdge::TopRight, tiling),
                    |h| {
                        h.child(
                            handle("client-window-resize-top-right", ResizeEdge::TopRight)
                                .top_0()
                                .right_0()
                                .w(corner_rw)
                                .h(corner_th),
                        )
                    },
                )
                .when(
                    Self::resize_edge_enabled(ResizeEdge::BottomRight, tiling),
                    |h| {
                        h.child(
                            handle("client-window-resize-bottom-right", ResizeEdge::BottomRight)
                                .bottom_0()
                                .right_0()
                                .w(corner_rw)
                                .h(corner_bh),
                        )
                    },
                )
                .when(
                    Self::resize_edge_enabled(ResizeEdge::BottomLeft, tiling),
                    |h| {
                        h.child(
                            handle("client-window-resize-bottom-left", ResizeEdge::BottomLeft)
                                .bottom_0()
                                .left_0()
                                .w(corner_lw)
                                .h(corner_bh),
                        )
                    },
                )
                .into_any_element(),
        )
    }
}

/// Transparent shadow margin per edge. Tiled edges have no margin; otherwise
/// each edge uses `shadow`. Also installs the matching input region and client
/// inset so the window frame and content agree.
pub(in crate::shell) fn apply_shadow_margins(
    window: &mut Window,
    shadow: f32,
) -> (f32, f32, f32, f32) {
    let tiling = match window.window_decorations() {
        Decorations::Client { tiling } if !window.is_maximized() && !window.is_fullscreen() => {
            tiling
        }
        _ => Tiling::tiled(),
    };
    let left = if tiling.left { 0.0 } else { shadow };
    let right = if tiling.right { 0.0 } else { shadow };
    let top = if tiling.top { 0.0 } else { shadow };
    let bottom = if tiling.bottom { 0.0 } else { shadow };
    set_shadow_input_region(window, left, right, top, bottom);
    window.set_client_inset(px(
        if matches!(window.window_decorations(), Decorations::Client { .. }) {
            shadow
        } else {
            0.0
        },
    ));
    (left, right, top, bottom)
}

// Native input regions exclude transparent shadows while retaining the entire
// visible frame, including resize handles on its inner edges.
pub(in crate::shell) fn set_shadow_input_region(
    window: &Window,
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
) {
    // On Linux the transparent shadow margin doubles as the edge-resize hit
    // area, so a resizable window keeps the whole surface interactive. Other
    // windows (and other platforms) leave the margin click-through and only the
    // visible panel receives input.
    let resize_margin = cfg!(target_os = "linux") && window.is_resizable();
    if resize_margin || (left == 0.0 && right == 0.0 && top == 0.0 && bottom == 0.0) {
        window.set_input_region(None);
    } else {
        let viewport = window.viewport_size();
        window.set_input_region(Some(&[Bounds::new(
            point(px(left), px(top)),
            size(
                (viewport.width - px(left + right)).max(px(1.0)),
                (viewport.height - px(top + bottom)).max(px(1.0)),
            ),
        )]));
    }
}

// Keep floating surfaces inside the desktop work area (the region system
// panels, docks and taskbars reserve). Panels often stay above application
// windows, so a menu covering that region receives no clicks there; clamping
// avoids the overlap on X11 desktops such as Linux Mint. Displays without a
// work-area protocol report full bounds and keep today's placement.
pub(in crate::shell) fn clamp_to_visible_area(
    bounds: Bounds<Pixels>,
    visible: Bounds<Pixels>,
) -> Bounds<Pixels> {
    let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let (vx, vy) = (f32::from(visible.origin.x), f32::from(visible.origin.y));
    let (vw, vh) = (
        f32::from(visible.size.width),
        f32::from(visible.size.height),
    );
    let clamped_x = x.clamp(vx, (vx + vw - w).max(vx));
    let clamped_y = y.clamp(vy, (vy + vh - h).max(vy));
    Bounds::new(point(px(clamped_x), px(clamped_y)), bounds.size)
}

pub(in crate::shell) fn clamp_popup_to_work_area(
    window: &Window,
    cx: &App,
    bounds: Bounds<Pixels>,
) -> Bounds<Pixels> {
    match window.display(cx) {
        Some(display) => clamp_to_visible_area(bounds, display.visible_bounds()),
        None => bounds,
    }
}
