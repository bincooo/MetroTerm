use super::*;

/// Detached menu surface anchored at content-relative `x`/`y`. Callers add
/// click-away guards and rows.
fn positioned_menu_panel(
    id: impl Into<gpui::ElementId>,
    ui: &UiTokens,
    x: f32,
    y: f32,
    width: f32,
) -> gpui::Stateful<gpui::Div> {
    metroterm_ui::create_menu_panel(id, ui)
        .occlude()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(width))
        .shadow(Workbench::floating_menu_shadows(ui))
}

impl Workbench {
    /// Split the tab the "more" popover was opened for, after closing the menu.
    fn terminal_more_split(&mut self, vertical: bool, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.terminal_more_target.clone();
        self.close_popovers();
        if let Some(idx) = target.and_then(|id| self.tabs.iter().position(|tab| tab.id == id)) {
            self.activate_terminal_tab(idx);
            self.split_terminal(vertical, window, cx);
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
                self.sender_target_bounds.get(),
                None,
                create_select_menu_height_at_scale(
                    SenderTargetMode::ALL.len(),
                    window.scale_factor(),
                ),
                METRO_SELECT_GAP,
            ),
            FloatingPopover::MonitorInterval => (
                self.monitor_interval_bounds.get(),
                None,
                create_select_menu_height_at_scale(3, window.scale_factor()),
                METRO_SELECT_GAP,
            ),
            FloatingPopover::MonitorProcessContext => (
                Some(Bounds::new(
                    point(
                        px(self.monitor_process_pos.0),
                        px(self.monitor_process_pos.1),
                    ),
                    size(px(1.0), px(1.0)),
                )),
                Some(px(260.0)),
                popup_menu_height_at_scale(5, 1, window.scale_factor()),
                0.0,
            ),
            FloatingPopover::ExplorerContext => (
                Some(Bounds::new(
                    point(
                        px(self.explorer_context_pos.0),
                        px(self.explorer_context_pos.1),
                    ),
                    size(px(1.0), px(1.0)),
                )),
                Some(px(196.0)),
                match self.explorer_context_target.as_ref() {
                    Some(ExplorerTarget::Folder(_)) => {
                        popup_menu_height_at_scale(5, 1, window.scale_factor())
                    }
                    Some(ExplorerTarget::Profile(_)) => {
                        popup_menu_height_at_scale(6, 2, window.scale_factor())
                    }
                    None => return,
                },
                0.0,
            ),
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
                    point(px(self.window_menu_x), px(self.window_menu_y)),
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
                let rows = self.filer_more_menu_rows();
                let separators = rows.iter().filter(|row| row.separator_before).count();
                (
                    self.filer_more_bounds.get(),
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
                    1 + DockPanelView::SWITCHER_VIEWS.len(),
                    1,
                    window.scale_factor(),
                ),
                METRO_SELECT_GAP,
            ),
            FloatingPopover::FilerRowContext => {
                let rows = self
                    .filer_row_context
                    .as_ref()
                    .map(|(target, ..)| self.filer_row_context_rows(target))
                    .unwrap_or_default();
                let separators = rows.iter().filter(|row| row.separator_before).count();
                (
                    Some(Bounds::new(
                        point(
                            px(self.filer_row_context_pos.0),
                            px(self.filer_row_context_pos.1),
                        ),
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
            let inset = px(metroterm_ui::METRO_COMPACT_SHADOW_INSET);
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
        let generation = self.menu_anim_seq;
        let wb = cx.entity();
        cx.defer(move |app| {
            if wb.read(app).active_popover != Some(kind) || wb.read(app).menu_anim_seq != generation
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
                    let inset = px(metroterm_ui::METRO_COMPACT_SHADOW_INSET);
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
        self.open_menu = None;
        self.open_submenu = None;
        self.hovered_menu_code = None;
        self.active_popover = None;
    }

    pub(in crate::shell) fn has_open_popover(&self) -> bool {
        self.open_menu.is_some() || self.active_popover.is_some()
    }
}

impl Workbench {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn render_floating_popover_layer(
        &self,
        geom: &WorkbenchGeometry,
        win_w: f32,
        win_h: f32,
        content_left: f32,
        content_top: f32,
        widths: [f32; 6],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;

        // Full-window occluding click-away layer: prevents ALL mouse events (hover, cursor, wheel,
        // click) from leaking into underlying panels while any floating menu/popover is open.
        div()
            .id("floating-menu-backdrop")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .cursor_default()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close_popovers();
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.close_popovers();
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, _, _, cx| {
                    this.close_popovers();
                    cx.notify();
                }),
            )
            // Keep menu bar hit targets clickable even while another popover is open.
            .children(TopMenu::ALL.into_iter().enumerate().map(|(idx, menu)| {
                let menu_width = widths[idx];
                let left_x = top_menu_left(&widths, idx);
                div()
                    .id(("menu-top-hit", idx))
                    .absolute()
                    .top(px(if self.native_decorations_active {
                        0.0
                    } else {
                        m.window_chrome_height
                    }))
                    .left(px(left_x))
                    .w(px(menu_width))
                    .h(px((m.menu_bar_height - 1.0).max(0.0)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            let next = if this.open_menu == Some(menu) {
                                None
                            } else {
                                Some(menu)
                            };
                            this.active_popover = None;
                            this.set_open_menu(next);
                            if next.is_some() {
                                this.show_native_top_menu(menu, window, cx);
                            }
                            cx.notify();
                        }),
                    )
            }))
            .when_some(
                self.open_menu.filter(|_| !self.native_workbench_popup_open),
                |el, open_menu| {
                    el.child(self.render_top_menu_dropdown(
                        open_menu,
                        win_w,
                        win_h,
                        content_top,
                        widths,
                        window,
                        cx,
                    ))
                },
            )
            .when_some(self.active_popover, |el, pop| {
                if self.native_workbench_popup_open {
                    return el;
                }
                let anim_seq = self.menu_anim_seq;
                match pop {
                    FloatingPopover::WindowMenu(idx) => {
                        let menu = [
                            (
                                "显示窗口",
                                0_u8,
                                idx != self.current_window,
                                Some(IconName::Layout),
                            ),
                            ("重命名窗口…", 1, true, Some(IconName::Rename)),
                            ("左移", 2, idx > 0, None),
                            ("右移", 3, idx + 1 < self.windows.len(), None),
                            ("新建窗口", 4, true, Some(IconName::Plus)),
                            ("关闭窗口", 5, self.windows.len() > 1, Some(IconName::Close)),
                        ];
                        // Leave room for the translated label and workspace shortcut together.
                        let menu_w = 220.0_f32;
                        let x = self.window_menu_x - content_left;
                        let y = self.window_menu_y - content_top;
                        el.child(
                            positioned_menu_panel("popover-window-menu", ui, x, y, menu_w)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .children(menu.into_iter().map(
                                    |(label, action, enabled, icon)| {
                                        div()
                                            .flex()
                                            .flex_col()
                                            .when(action == 2 || action == 4, |el| {
                                                el.child(create_menu_separator(ui))
                                            })
                                            .child(
                                                create_menu_row(
                                                    ("window-menu-item", action as usize),
                                                    gpui::transparent_black(),
                                                )
                                                .pr(px(10.0))
                                                .gap(px(8.0))
                                                .text_size(metroterm_ui::ui_text_size(11.5))
                                                .text_color(to_hsla(if enabled {
                                                    ui.ink
                                                } else {
                                                    ui.muted
                                                }))
                                                .when(enabled, |e| {
                                                    e.cursor_pointer()
                                                        .hover(|s| s.bg(to_hsla(ui.menu_hover)))
                                                })
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        this.close_popovers();
                                                        if enabled {
                                                            match action {
                                                                0 => this
                                                                    .switch_window(idx, window, cx),
                                                                1 => this.ask_window_dialog(
                                                                    WindowDialog::Rename(idx),
                                                                    window,
                                                                    cx,
                                                                ),
                                                                2 => this.move_window(idx, -1, cx),
                                                                3 => this.move_window(idx, 1, cx),
                                                                4 => this.new_window(window, cx),
                                                                5 => this.ask_window_dialog(
                                                                    WindowDialog::Close(idx),
                                                                    window,
                                                                    cx,
                                                                ),
                                                                _ => {}
                                                            }
                                                        }
                                                        cx.notify();
                                                    },
                                                ))
                                                .child(
                                                    div()
                                                        .w(px(16.0))
                                                        .flex_shrink_0()
                                                        .flex()
                                                        .items_center()
                                                        .when_some(icon, |el, icon| {
                                                            el.child(create_icon(
                                                                icon,
                                                                15.0,
                                                                to_hsla(ui.muted),
                                                            ))
                                                        }),
                                                )
                                                .child(div().flex_1().child(tr_legacy(label)))
                                                .when(action == 0 && idx < 9, |el| {
                                                    el.child(
                                                        div().text_color(to_hsla(ui.muted)).child(
                                                            format!("Ctrl+Shift+{}", idx + 1),
                                                        ),
                                                    )
                                                }),
                                            )
                                    },
                                )),
                        )
                    }
                    FloatingPopover::MonitorProcessContext => {
                        if self.monitor_process_target.is_none() {
                            return el;
                        }
                        let menu_w = 260.0_f32;
                        let x = self.monitor_process_pos.0 - content_left;
                        let y = self.monitor_process_pos.1 - content_top;
                        let rows = monitor_context_rows();
                        el.child(
                            positioned_menu_panel("popover-monitor-process", ui, x, y, menu_w)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                                .on_scroll(|_, _, cx| cx.stop_propagation())
                                .children(rows.into_iter().enumerate().map(
                                    |(i, (icon, label, shortcut, action))| {
                                        div()
                                            .flex()
                                            .flex_col()
                                            .when(i == 2, |el| el.child(create_menu_separator(ui)))
                                            .child(
                                                Self::filer_menu_item(
                                                    match i {
                                                        0 => "monitor-proc-stop",
                                                        1 => "monitor-proc-kill",
                                                        2 => "monitor-proc-copy-pid",
                                                        3 => "monitor-proc-copy-name",
                                                        _ => "monitor-proc-copy-command",
                                                    },
                                                    icon,
                                                    label,
                                                    shortcut,
                                                    action.permitted(
                                                        self.monitor_process_target.as_ref(),
                                                    ),
                                                    ui,
                                                )
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        this.monitor_process_action(
                                                            action, window, cx,
                                                        );
                                                    },
                                                )),
                                            )
                                    },
                                )),
                        )
                    }
                    FloatingPopover::ExplorerContext => {
                        let Some(target) = self.explorer_context_target.clone() else {
                            return el;
                        };
                        let favorite = if let ExplorerTarget::Profile(id) = &target {
                            self.explorer
                                .profiles
                                .iter()
                                .find(|p| &p.id == id)
                                .is_some_and(|p| p.favorite)
                        } else {
                            false
                        };
                        let items = explorer_context_rows(&target, favorite);
                        let menu_w = 196.0_f32;
                        let x = self.explorer_context_pos.0 - content_left;
                        let y = self.explorer_context_pos.1 - content_top;
                        el.child(
                            positioned_menu_panel("popover-explorer-context", ui, x, y, menu_w)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                                .children(items.into_iter().map(|(icon, label, action)| {
                                    if let Some(icon) = icon {
                                        let target = target.clone();
                                        create_menu_row(
                                            ("explorer-menu-item", action as usize),
                                            gpui::transparent_black(),
                                        )
                                        .pr(px(10.0))
                                        .gap(px(8.0))
                                        .text_size(metroterm_ui::ui_text_size(11.5))
                                        .text_color(to_hsla(ui.ink))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(to_hsla(ui.menu_hover)))
                                        .child(create_icon(icon, 14.0, to_hsla(ui.muted)))
                                        .child(tr_legacy(label))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.handle_explorer_menu_action(
                                                target.clone(),
                                                action,
                                                window,
                                                cx,
                                            );
                                        }))
                                        .into_any_element()
                                    } else {
                                        create_menu_separator(ui).into_any_element()
                                    }
                                })),
                        )
                    }
                    FloatingPopover::TerminalTextContext => {
                        let Some(tab) = self
                            .terminal_context_target
                            .as_ref()
                            .and_then(|id| self.tabs.iter().find(|tab| &tab.id == id))
                        else {
                            return el;
                        };
                        let view = tab.primary_view.read(cx);
                        let selected = view.has_selection();
                        let has_line = view.context_line.is_some();
                        let menu_width = terminal_text_context_width(window);
                        let (x, y) = terminal_fallback_menu_origin(
                            self.terminal_context_pos,
                            (content_left, content_top),
                            (win_w, win_h),
                            menu_width,
                        );
                        el.child(
                            metroterm_ui::create_menu_panel("popover-terminal-text", ui)
                                .occlude()
                                .absolute()
                                .left(px(x))
                                .top(px(y))
                                .w(px(menu_width.min(win_w)))
                                .max_h(px(win_h))
                                .shadow(Self::floating_menu_shadows(ui))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                                .on_scroll(|_, _, cx| cx.stop_propagation())
                                .child(
                                    metroterm_ui::create_menu_scroll_content(
                                        "terminal-text-menu-scroll",
                                    )
                                    .children(
                                        terminal_text_context_rows(selected, has_line)
                                            .into_iter()
                                            .map(|item| {
                                                let row = metroterm_ui::create_icon_menu_row(
                                                    ("terminal-text-menu-item", item.action),
                                                    item.icon,
                                                    tr(item.label),
                                                    item.hint,
                                                    item.enabled,
                                                    ui,
                                                )
                                                .when(item.enabled, |el| {
                                                    el.on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.handle_terminal_text_context_action(
                                                            item.action,
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                ))
                                                });
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .when(item.separator_before, |el| {
                                                        el.child(create_menu_separator(ui))
                                                    })
                                                    .child(row)
                                            }),
                                    ),
                                ),
                        )
                    }
                    FloatingPopover::TerminalTabContext => {
                        let Some(target) = self.terminal_context_target.as_ref() else {
                            return el;
                        };
                        let Some(tab) = self.tabs.iter().find(|tab| &tab.id == target) else {
                            return el;
                        };
                        let group = self
                            .terminal_split
                            .as_ref()
                            .and_then(|tree| tree.group(target))
                            .unwrap_or_default();
                        let can_move = group.len() > 1;
                        let can_restore = tab.title != tab.default_title;
                        let menu_w = 260.0_f32;
                        let x = self.terminal_context_pos.0 - content_left;
                        let y = self.terminal_context_pos.1 - content_top;
                        let rows = terminal_tab_context_rows(can_restore, can_move);
                        el.child(
                            positioned_menu_panel("popover-terminal-tab", ui, x, y, menu_w)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                                .on_scroll(|_, _, cx| cx.stop_propagation())
                                .children(rows.into_iter().map(
                                    |(action, icon, label, hint, enabled)| {
                                        let color =
                                            if enabled { ui.ink } else { ui.stepper_disabled };
                                        let muted = if enabled {
                                            ui.muted
                                        } else {
                                            ui.stepper_disabled
                                        };
                                        let row = create_menu_row(
                                            ("terminal-tab-menu-item", action),
                                            gpui::transparent_black(),
                                        )
                                        .pr(px(10.0))
                                        .gap(px(8.0))
                                        .when(enabled, |el| {
                                            el.cursor_pointer()
                                                .hover(|style| style.bg(to_hsla(ui.menu_hover)))
                                        })
                                        .child(div().w(px(14.0)).flex_shrink_0().when_some(
                                            icon,
                                            |el, icon| {
                                                el.child(create_icon(icon, 14.0, to_hsla(muted)))
                                            },
                                        ))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_size(metroterm_ui::ui_text_size(12.0))
                                                .text_color(to_hsla(color))
                                                .child(tr(label)),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(metroterm_ui::ui_text_size(11.0))
                                                .text_color(to_hsla(muted))
                                                .child(hint),
                                        )
                                        .when(
                                            enabled,
                                            |el| {
                                                el.on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.handle_terminal_tab_context_action(
                                                            action, window, cx,
                                                        );
                                                    },
                                                ))
                                            },
                                        );
                                        div()
                                            .flex()
                                            .flex_col()
                                            .when(matches!(action, 2 | 5 | 7), |el| {
                                                el.child(create_menu_separator(ui))
                                            })
                                            .child(row)
                                    },
                                )),
                        )
                    }
                    FloatingPopover::TerminalMore => {
                        let menu_w = 244.0;
                        let is_split = self
                            .terminal_split
                            .as_ref()
                            .is_some_and(|tree| tree.leaf_count() > 1);
                        let menu_h = popup_menu_height_at_scale(
                            if is_split { 4 } else { 3 },
                            1,
                            window.scale_factor(),
                        );
                        let (left_x, _, top_y, opens_down) =
                            if let Some(b) = self.terminal_more_anchor {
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
                            } else {
                                (
                                    (geom.terminal_panel.right() - menu_w - 6.0).max(6.0),
                                    menu_w,
                                    (geom.terminal_panel.y
                                        + m.tab_bar_height
                                        + m.terminal_toolbar_height
                                        + 4.0)
                                        .max(6.0),
                                    true,
                                )
                            };
                        let slide_dir = if opens_down { -5.0_f32 } else { 5.0_f32 };
                        let row =
                            |id: &'static str,
                             icon: Option<IconName>,
                             label: &'static str,
                             hint: &'static str| {
                                create_menu_row(id, gpui::transparent_black())
                                    .pr(px(10.0))
                                    .gap(px(8.0))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(to_hsla(ui.menu_hover)))
                                    .child(div().w(px(14.0)).flex_shrink_0().when_some(
                                        icon,
                                        |el, icon| {
                                            el.child(create_icon(icon, 14.0, to_hsla(ui.muted)))
                                        },
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(metroterm_ui::ui_text_size(12.0))
                                            .text_color(to_hsla(ui.ink))
                                            .child(tr(label)),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(metroterm_ui::ui_text_size(11.0))
                                            .text_color(to_hsla(ui.muted))
                                            .child(hint),
                                    )
                            };
                        el.child(
                            metroterm_ui::create_menu_panel("popover-terminal-more", ui)
                                .occlude()
                                .absolute()
                                .top(px(top_y))
                                .left(px(left_x))
                                .w(px(menu_w))
                                .shadow(Self::floating_menu_shadows(ui))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_scroll(|_, _, cx| cx.stop_propagation())
                                .child(
                                    row(
                                        "pane-split-row",
                                        Some(IconName::SplitRow),
                                        "Split Left / Right",
                                        "Ctrl+B %",
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.terminal_more_split(false, window, cx);
                                        },
                                    )),
                                )
                                .child(
                                    row(
                                        "pane-split-column",
                                        Some(IconName::SplitColumn),
                                        "Split Top / Bottom",
                                        "Ctrl+B \"",
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.terminal_more_split(true, window, cx);
                                        },
                                    )),
                                )
                                .when(is_split, |el| {
                                    el.child(
                                        row("pane-zoom", None, "Zoom Pane", "Ctrl+B z").on_click(
                                            cx.listener(|this, _, window, cx| {
                                                let target = this.terminal_more_target.clone();
                                                this.close_popovers();
                                                if let Some(idx) = target.and_then(|id| {
                                                    this.tabs.iter().position(|tab| tab.id == id)
                                                }) {
                                                    this.activate_terminal_tab(idx);
                                                    this.run_tmux_command(
                                                        "z", false, false, window, cx,
                                                    );
                                                }
                                            }),
                                        ),
                                    )
                                    .child(create_menu_separator(ui))
                                    .child(
                                        row("pane-close", None, "Close Pane", "Ctrl+B x").on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.terminal_more_close_pane(window, cx);
                                            }),
                                        ),
                                    )
                                })
                                .when(!is_split, |el| {
                                    el.child(create_menu_separator(ui)).child(
                                        row("pane-close-all", None, "Close all tabs", "").on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.terminal_more_close_pane(window, cx);
                                            }),
                                        ),
                                    )
                                })
                                .with_animation(
                                    ("pop-tm-anim", anim_seq),
                                    Animation::new(Duration::from_millis(135))
                                        .with_easing(|t| 1.0 - (1.0 - t).powi(4)),
                                    move |el, delta| {
                                        el.opacity(0.18 + 0.82 * delta)
                                            .top(px(top_y + slide_dir * (1.0 - delta)))
                                    },
                                ),
                        )
                    }
                    FloatingPopover::FilerRowContext => {
                        let Some((target, directory, lease)) = self.filer_row_context.as_ref()
                        else {
                            return el;
                        };
                        if !self.filer_row_context_is_valid(target, directory, lease.as_ref()) {
                            return el;
                        }
                        let menu_w = FILER_MENU_WIDTH;
                        let x = self.filer_row_context_pos.0 - content_left;
                        let y = self.filer_row_context_pos.1 - content_top;
                        let rows = self.filer_row_context_rows(target);
                        el.child(
                            positioned_menu_panel("popover-filer-row", ui, x, y, menu_w)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                                .on_scroll(|_, _, cx| cx.stop_propagation())
                                .children(rows.into_iter().map(
                                    |FilerMenuRow {
                                         action,
                                         icon,
                                         label,
                                         hint,
                                         enabled,
                                         separator_before,
                                         ..
                                     }| {
                                        let row = create_menu_row(
                                            ("filer-context-item", action),
                                            gpui::transparent_black(),
                                        )
                                        .gap(px(8.0))
                                        .when(enabled, |el| {
                                            el.cursor_pointer()
                                                .hover(|style| style.bg(to_hsla(ui.menu_hover)))
                                        })
                                        .when(!enabled, |el| el.opacity(0.45))
                                        .child(create_icon(icon, 14.0, to_hsla(ui.muted)))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_size(metroterm_ui::ui_text_size(11.5))
                                                .text_color(to_hsla(ui.ink))
                                                .child(tr(label)),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(metroterm_ui::ui_text_size(11.0))
                                                .text_color(to_hsla(ui.muted))
                                                .child(hint),
                                        )
                                        .when(
                                            enabled,
                                            |el| {
                                                el.on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.handle_filer_row_context_action(
                                                            action, window, cx,
                                                        )
                                                    },
                                                ))
                                            },
                                        );
                                        div()
                                            .flex()
                                            .flex_col()
                                            .when(separator_before, |el| {
                                                el.child(create_menu_separator(ui))
                                            })
                                            .child(row)
                                    },
                                )),
                        )
                    }
                    FloatingPopover::FilerMore => el.child(self.render_filer_more_popover(
                        geom,
                        win_w,
                        win_h,
                        content_left,
                        content_top,
                        anim_seq,
                        window.scale_factor(),
                        cx,
                    )),
                    FloatingPopover::PaneSettings(zone, pane_idx) => {
                        let menu_w = 164.0_f32;
                        // Split row, separator, and five panel views.
                        let menu_h = popup_menu_height_at_scale(6, 1, window.scale_factor());
                        let anchor = self
                            .pane_settings_bounds
                            .borrow()
                            .get(&(zone, pane_idx))
                            .copied();
                        let (left_x, _, top_y, opens_down) = if let Some(b) = anchor {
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
                        } else {
                            (
                                (win_w - menu_w - 12.0).max(6.0),
                                menu_w,
                                (geom.right_panel.y + m.pane_title_height).max(58.0),
                                true,
                            )
                        };
                        let slide_dir = if opens_down { -5.0_f32 } else { 5.0_f32 };
                        let pane_tabs: Vec<DockPanelView> = self
                            .dock_panes
                            .panes(zone)
                            .get(pane_idx)
                            .map(|p| p.open_tabs.clone())
                            .unwrap_or_default();

                        el.child(
                            metroterm_ui::create_menu_panel("popover-pane-settings", ui)
                                .occlude()
                                .absolute()
                                .top(px(top_y))
                                .left(px(left_x))
                                .w(px(menu_w))
                                .shadow(Self::floating_menu_shadows(ui))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_scroll(|_, _, cx| cx.stop_propagation())
                                .child({
                                    // Match the existing dock resize threshold: both resulting
                                    // panes must remain large enough to render and resize.
                                    let minimum = 2.0 * 85.0 + m.splitter_hairline;
                                    let can_split = self
                                        .pane_split_spans
                                        .borrow()
                                        .get(&(zone, pane_idx))
                                        .is_some_and(|span| *span >= minimum);
                                    create_menu_row("pop-pane-split", gpui::transparent_black())
                                        .pr(px(10.0))
                                        .gap(px(8.0))
                                        .text_size(metroterm_ui::ui_text_size(11.5))
                                        .text_color(to_hsla(if can_split {
                                            ui.ink
                                        } else {
                                            ui.faint
                                        }))
                                        .when(can_split, |row| {
                                            row.cursor_pointer()
                                                .hover(|s| s.bg(to_hsla(ui.menu_hover)))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.close_popovers();
                                                    let still_fits = this
                                                        .pane_split_spans
                                                        .borrow()
                                                        .get(&(zone, pane_idx))
                                                        .is_some_and(|span| *span >= minimum);
                                                    if still_fits
                                                        && this
                                                            .dock_panes
                                                            .split_pane(zone, pane_idx)
                                                    {
                                                        this.status_message = "已分割面板".into();
                                                        this.persist_workspaces();
                                                    } else {
                                                        this.status_message =
                                                            "面板空间不足，无法分割".into();
                                                    }
                                                    cx.notify();
                                                }))
                                        })
                                        .child(create_icon(
                                            IconName::Layout,
                                            14.0,
                                            to_hsla(if can_split { ui.muted } else { ui.faint }),
                                        ))
                                        .child(tr("Split"))
                                })
                                .child(create_menu_separator(ui))
                                .children(
                                    DockPanelView::SWITCHER_VIEWS.into_iter().enumerate().map(
                                        |(i, view)| {
                                            let checked = pane_tabs.contains(&view);
                                            create_menu_row(
                                                ("pop-pane-view", i),
                                                gpui::transparent_black(),
                                            )
                                            .pr(px(10.0))
                                            .hover(|s| s.bg(to_hsla(ui.menu_hover)))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.close_popovers();
                                                this.select_dock_view(zone, pane_idx, view);
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .w(px(14.0))
                                                    .h(px(14.0))
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .when(checked, |slot| {
                                                        slot.child(
                                                            div()
                                                                .w(px(6.0))
                                                                .h(px(6.0))
                                                                .bg(to_hsla(ui.menu_check)),
                                                        )
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(metroterm_ui::ui_text_size(11.5))
                                                    .text_color(to_hsla(ui.ink))
                                                    .child(tr_legacy(view.label_zh())),
                                            )
                                        },
                                    ),
                                )
                                .with_animation(
                                    ("pop-pane-anim", anim_seq),
                                    Animation::new(Duration::from_millis(135))
                                        .with_easing(|t| 1.0 - (1.0 - t).powi(4)),
                                    move |el, delta| {
                                        el.opacity(0.18 + 0.82 * delta)
                                            .top(px(top_y + slide_dir * (1.0 - delta)))
                                    },
                                ),
                        )
                    }
                    FloatingPopover::MonitorInterval => {
                        let menu_h = create_select_menu_height_at_scale(3, window.scale_factor());
                        let (left, width, top, actual_h, _) =
                            if let Some(b) = self.monitor_interval_bounds.get() {
                                create_select_popup_rect_fit(
                                    b.origin.x / px(1.0) - content_left,
                                    b.origin.y / px(1.0) - content_top,
                                    b.size.width / px(1.0),
                                    b.size.height / px(1.0),
                                    menu_h,
                                    win_h,
                                )
                            } else {
                                (
                                    win_w - 100.0,
                                    70.0,
                                    (if self.native_decorations_active {
                                        0.0
                                    } else {
                                        m.window_chrome_height
                                    }) + m.menu_bar_height
                                        + 60.0,
                                    menu_h,
                                    true,
                                )
                            };
                        let rows = [1u64, 2, 5]
                            .into_iter()
                            .enumerate()
                            .map(|(i, secs)| {
                                create_select_option(
                                    ("monitor-interval-option", i),
                                    ui,
                                    self.monitor_interval_secs == secs,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_monitor_interval(secs);
                                    this.close_popovers();
                                    cx.notify();
                                }))
                                .child(create_select_value(if self.language == Language::English {
                                    format!("{secs} s")
                                } else {
                                    format!("{secs} 秒")
                                }))
                                .into_any_element()
                            })
                            .collect();
                        el.child(
                            create_select_menu("monitor-interval-menu", ui)
                                .absolute()
                                .top(px(top))
                                .left(px(left))
                                .w(px(width))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .h(px(actual_h))
                                .child(create_select_scroll_area(
                                    "monitor-select-list",
                                    rows,
                                    &self.monitor_select_scroll,
                                    ui,
                                    menu_h > actual_h + 0.5,
                                )),
                        )
                    }
                    FloatingPopover::SenderTarget => {
                        let menu_h = create_select_menu_height_at_scale(
                            SenderTargetMode::ALL.len(),
                            window.scale_factor(),
                        );
                        let (left_x, select_w, top_y, actual_h, opens_down) =
                            if let Some(b) = self.sender_target_bounds.get() {
                                Self::resolve_sender_target_popup_rect(
                                    b.origin.x / px(1.0) - content_left,
                                    b.origin.y / px(1.0) - content_top,
                                    b.size.width / px(1.0),
                                    b.size.height / px(1.0),
                                    menu_h,
                                    win_h,
                                )
                            } else {
                                let fallback_x = (geom.footer_sender_panel.x + 412.0)
                                    .min(win_w - 156.0)
                                    .max(8.0);
                                let fallback_y =
                                    geom.footer_sender_panel.y + m.pane_title_height + 30.0;
                                (fallback_x, 148.0, fallback_y, menu_h, true)
                            };
                        let rows = SenderTargetMode::ALL
                            .into_iter()
                            .enumerate()
                            .map(|(i, mode)| {
                                create_select_option(
                                    ("pop-st-mode", i),
                                    ui,
                                    self.sender.target_mode == mode,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.close_popovers();
                                    this.sender.target_mode = mode;
                                    cx.notify();
                                }))
                                .child(create_select_value(tr(mode.label())))
                                .into_any_element()
                            })
                            .collect();
                        let slide_dir = if opens_down { -5.0_f32 } else { 5.0_f32 };

                        el.child(
                            create_select_menu("popover-sender-target", ui)
                                .absolute()
                                .top(px(top_y))
                                .left(px(left_x))
                                .w(px(select_w))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_scroll(|_, _, cx| cx.stop_propagation())
                                .h(px(actual_h))
                                .child(create_select_scroll_area(
                                    "sender-select-list",
                                    rows,
                                    &self.sender_select_scroll,
                                    ui,
                                    menu_h > actual_h + 0.5,
                                ))
                                .with_animation(
                                    ("pop-st-anim", anim_seq),
                                    Animation::new(Duration::from_millis(135))
                                        .with_easing(|t| 1.0 - (1.0 - t).powi(4)),
                                    move |el, delta| {
                                        el.opacity(0.18 + 0.82 * delta)
                                            .top(px(top_y + slide_dir * (1.0 - delta)))
                                    },
                                ),
                        )
                    }
                }
            })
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
    let inset = px(metroterm_ui::METRO_COMPACT_SHADOW_INSET);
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
    let inset = metroterm_ui::METRO_COMPACT_SHADOW_INSET;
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
    let inset = metroterm_ui::METRO_COMPACT_SHADOW_INSET;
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
    let inset = px(metroterm_ui::METRO_COMPACT_SHADOW_INSET);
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
            | FloatingPopover::TerminalTextContext
            | FloatingPopover::FilerRowContext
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
    let inset = px(metroterm_ui::METRO_COMPACT_SHADOW_INSET);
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
                if wb.menu_anim_seq == generation {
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
