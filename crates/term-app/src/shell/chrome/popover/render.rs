//! 浮动弹层的 GPUI 渲染。

use super::*;

/// Content-area geometry that in-window popovers are positioned in.
#[derive(Clone, Copy)]
struct PopoverArea<'a> {
    geom: &'a WorkbenchGeometry,
    win_w: f32,
    win_h: f32,
    content_left: f32,
    content_top: f32,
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
                            let next = if this.menu_state.open_menu == Some(menu) {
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
                self.menu_state
                    .open_menu
                    .filter(|_| !self.native_workbench_popup_open),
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
            .children(
                self.active_popover
                    .filter(|_| !self.native_workbench_popup_open)
                    .and_then(|popover| {
                        let area = PopoverArea {
                            geom,
                            win_w,
                            win_h,
                            content_left,
                            content_top,
                        };
                        self.render_popover(popover, area, window, cx)
                    }),
            )
    }

    fn render_popover(
        &self,
        popover: FloatingPopover,
        area: PopoverArea,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match popover {
            FloatingPopover::WindowMenu(idx) => self.window_menu_popover(idx, area, cx),
            FloatingPopover::MonitorProcessContext => self.monitor_process_popover(area, cx),
            FloatingPopover::ExplorerContext => self.explorer_context_popover(area, cx),
            FloatingPopover::TerminalTextContext => self.terminal_text_popover(area, window, cx),
            FloatingPopover::SessionListContext => self.session_list_popover(area, cx),
            FloatingPopover::TerminalTabContext => self.terminal_tab_popover(area, cx),
            FloatingPopover::TerminalMore => self.terminal_more_popover(area, window, cx),
            FloatingPopover::FilerRowContext => self.filer_row_popover(area, cx),
            FloatingPopover::FilerBlankContext | FloatingPopover::FilerMore => {
                self.filer_more_popover(area, window, cx)
            }
            FloatingPopover::PaneSettings(zone, pane_idx) => {
                self.pane_settings_popover(zone, pane_idx, area, window, cx)
            }
            FloatingPopover::MonitorInterval => self.monitor_interval_popover(area, window, cx),
            FloatingPopover::SenderTarget => self.sender_target_popover(area, window, cx),
        }
    }

    fn window_menu_popover(
        &self,
        idx: usize,
        area: PopoverArea,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let PopoverArea {
            content_left,
            content_top,
            ..
        } = area;
        let ui = &self.theme.ui;

        // Leave room for the translated label and workspace shortcut together.
        let menu_w = 220.0_f32;
        let x = self.menu_state.window_menu_x - content_left;
        let y = self.menu_state.window_menu_y - content_top;
        Some(
            positioned_menu_panel("popover-window-menu", ui, x, y, menu_w)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .children(self.window_menu_items(idx).into_iter().map(|item| {
                    let (_, action, enabled, _) = item;
                    let row = window_menu_row("window-menu-item", idx, item, ui)
                        .pr(px(10.0))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_popovers();
                            if enabled {
                                this.run_window_menu_action(idx, action, window, cx);
                            }
                            cx.notify();
                        }));
                    menu_entry(action == 2 || action == 4, row, ui)
                }))
                .into_any_element(),
        )
    }

    fn monitor_process_popover(
        &self,
        area: PopoverArea,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let PopoverArea {
            content_left,
            content_top,
            ..
        } = area;
        let ui = &self.theme.ui;

        let (x, y) = {
            let pos = self.monitor_panel.read(&*cx).process_pos();
            (pos.0 - content_left, pos.1 - content_top)
        };
        let menu = self.monitor_panel.update(&mut *cx, |panel, pcx| {
            panel.render_process_menu(ui, x, y, 260.0, pcx)
        });
        Some(menu.into_any_element())
    }

    fn explorer_context_popover(
        &self,
        area: PopoverArea,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let PopoverArea {
            content_left,
            content_top,
            ..
        } = area;
        let ui = &self.theme.ui;

        let (x, y) = {
            let pos = self.explorer_panel.read(&*cx).context_pos();
            (pos.0 - content_left, pos.1 - content_top)
        };
        let menu = self.explorer_panel.update(&mut *cx, |panel, pcx| {
            panel.render_context_menu(ui, x, y, 196.0, pcx)
        });
        Some(menu.into_any_element())
    }

    fn terminal_text_popover(
        &self,
        area: PopoverArea,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let PopoverArea {
            win_w,
            win_h,
            content_left,
            content_top,
            ..
        } = area;
        let ui = &self.theme.ui;

        let tab = self
            .terminal_context_target
            .as_ref()
            .and_then(|id| self.tabs.iter().find(|tab| &tab.id == id))?;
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
        Some(
            term_ui::create_menu_panel("popover-terminal-text", ui)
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
                    term_ui::create_menu_scroll_content("terminal-text-menu-scroll").children(
                        terminal_text_menu_entries(
                            "terminal-text-menu-item",
                            selected,
                            has_line,
                            ui,
                            |action| {
                                cx.listener(move |this, _, window, cx| {
                                    this.handle_terminal_text_context_action(action, window, cx);
                                })
                            },
                        ),
                    ),
                )
                .into_any_element(),
        )
    }

    fn session_list_popover(
        &self,
        area: PopoverArea,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let PopoverArea {
            content_left,
            content_top,
            ..
        } = area;
        let ui = &self.theme.ui;

        let valid = self
            .session_panel
            .read(&*cx)
            .context_target()
            .is_some_and(|target| self.tabs.iter().any(|tab| tab.id.as_str() == target));
        if !valid {
            return None;
        }
        let (x, y) = {
            let pos = self.session_panel.read(&*cx).context_pos();
            (pos.0 - content_left, pos.1 - content_top)
        };
        let menu = self.session_panel.update(&mut *cx, |panel, pcx| {
            panel.render_context_menu(ui, x, y, 220.0, pcx)
        });
        Some(menu.into_any_element())
    }

    fn terminal_tab_popover(
        &self,
        area: PopoverArea,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let PopoverArea {
            content_left,
            content_top,
            ..
        } = area;
        let ui = &self.theme.ui;

        let target = self.terminal_context_target.as_ref()?;
        let tab = self.tabs.iter().find(|tab| &tab.id == target)?;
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
        Some(
            positioned_menu_panel("popover-terminal-tab", ui, x, y, menu_w)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .children(terminal_tab_menu_entries(
                    "terminal-tab-menu-item",
                    can_restore,
                    can_move,
                    ui,
                    |action| {
                        cx.listener(move |this, _, window, cx| {
                            this.handle_terminal_tab_context_action(action, window, cx);
                        })
                    },
                ))
                .into_any_element(),
        )
    }

    fn terminal_more_popover(
        &self,
        area: PopoverArea,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let PopoverArea {
            geom,
            win_w,
            win_h,
            content_left,
            content_top,
            ..
        } = area;
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;
        let anim_seq = self.menu_state.menu_anim_seq;

        let menu_w = 244.0;
        let is_split = self.terminal_is_split();
        let menu_h =
            popup_menu_height_at_scale(if is_split { 4 } else { 3 }, 1, window.scale_factor());
        let (left_x, _, top_y, opens_down) = if let Some(b) = self.terminal_more_anchor {
            Self::popup_rect_for_bounds(b, content_left, content_top, menu_w, menu_h, win_w, win_h)
        } else {
            (
                (geom.terminal_panel.right() - menu_w - 6.0).max(6.0),
                menu_w,
                (geom.terminal_panel.y + m.tab_bar_height + m.terminal_toolbar_height + 4.0)
                    .max(6.0),
                true,
            )
        };
        let slide_dir = if opens_down { -5.0_f32 } else { 5.0_f32 };
        let row =
            |action: usize, icon: Option<IconName>, label: &'static str, hint: &'static str| {
                create_menu_row(
                    ("terminal-more-menu-item", action),
                    gpui::transparent_black(),
                )
                .pr(px(10.0))
                .gap(px(8.0))
                .cursor_pointer()
                .hover(|style| style.bg(to_hsla(ui.menu_hover)))
                .child(
                    div()
                        .w(px(14.0))
                        .flex_shrink_0()
                        .when_some(icon, |el, icon| {
                            el.child(create_icon(icon, 14.0, to_hsla(ui.muted)))
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(term_ui::ui_text_size(12.0))
                        .text_color(to_hsla(ui.ink))
                        .child(i18n(label)),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(term_ui::ui_text_size(11.0))
                        .text_color(to_hsla(ui.muted))
                        .child(hint),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run_terminal_more_action(action, window, cx);
                }))
            };
        Some(
            term_ui::create_menu_panel("popover-terminal-more", ui)
                .occlude()
                .absolute()
                .top(px(top_y))
                .left(px(left_x))
                .w(px(menu_w))
                .shadow(Self::floating_menu_shadows(ui))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .children(self.terminal_more_items().into_iter().map(
                    |(action, icon, label, hint)| {
                        menu_entry(
                            action == 2 || action == 4,
                            row(action, icon, label, hint),
                            ui,
                        )
                    },
                ))
                .with_animation(
                    ("pop-tm-anim", anim_seq),
                    Animation::new(Duration::from_millis(135))
                        .with_easing(|t| 1.0 - (1.0 - t).powi(4)),
                    move |el, delta| {
                        el.opacity(0.18 + 0.82 * delta)
                            .top(px(top_y + slide_dir * (1.0 - delta)))
                    },
                )
                .into_any_element(),
        )
    }

    fn filer_row_popover(&self, area: PopoverArea, cx: &mut Context<Self>) -> Option<AnyElement> {
        let PopoverArea {
            content_left,
            content_top,
            ..
        } = area;
        let ui = &self.theme.ui;

        if !self.files_row_context_valid(&*cx) {
            return None;
        }
        let menu_w = FILER_MENU_WIDTH;
        let rows = self.files_row_context_menu_rows(&*cx);
        let pos = self.files_panel.read(&*cx).row_context_pos();
        let x = pos.0 - content_left;
        let y = pos.1 - content_top;
        let menu = self.files_panel.update(&mut *cx, |panel, pcx| {
            panel.render_row_context_menu(ui, rows, x, y, menu_w, pcx)
        });
        Some(menu.into_any_element())
    }

    fn filer_more_popover(
        &self,
        area: PopoverArea,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let PopoverArea {
            geom,
            win_w,
            win_h,
            content_left,
            content_top,
            ..
        } = area;
        let anim_seq = self.menu_state.menu_anim_seq;

        let menu = self.render_filer_more_popover_panel(
            geom,
            win_w,
            win_h,
            content_left,
            content_top,
            anim_seq,
            window.scale_factor(),
            cx,
        );
        Some(menu.into_any_element())
    }

    fn pane_settings_popover(
        &self,
        zone: DockZone,
        pane_idx: usize,
        area: PopoverArea,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let PopoverArea {
            geom,
            win_w,
            win_h,
            content_left,
            content_top,
            ..
        } = area;
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;
        let anim_seq = self.menu_state.menu_anim_seq;

        let menu_w = 164.0_f32;
        // Split row, separator, and five panel views.
        let menu_h = popup_menu_height_at_scale(6, 1, window.scale_factor());
        let anchor = self
            .pane_settings_bounds
            .borrow()
            .get(&(zone, pane_idx))
            .copied();
        let (left_x, _, top_y, opens_down) = if let Some(b) = anchor {
            Self::popup_rect_for_bounds(b, content_left, content_top, menu_w, menu_h, win_w, win_h)
        } else {
            (
                (win_w - menu_w - 12.0).max(6.0),
                menu_w,
                (geom.right_panel.y + m.pane_title_height).max(58.0),
                true,
            )
        };
        let slide_dir = if opens_down { -5.0_f32 } else { 5.0_f32 };
        let pane_tabs = self.pane_open_tabs(zone, pane_idx);
        let can_split = self.can_split_pane(zone, pane_idx);

        Some(
            term_ui::create_menu_panel("popover-pane-settings", ui)
                .occlude()
                .absolute()
                .top(px(top_y))
                .left(px(left_x))
                .w(px(menu_w))
                .shadow(Self::floating_menu_shadows(ui))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(
                    pane_split_row("pop-pane-split", can_split, ui)
                        .pr(px(10.0))
                        .when(can_split, |row| {
                            row.on_click(cx.listener(move |this, _, _, cx| {
                                this.split_pane_from_menu(zone, pane_idx, cx);
                            }))
                        }),
                )
                .child(create_menu_separator(ui))
                .children(self.panel_registry.switcher().into_iter().enumerate().map(
                    |(i, plugin)| {
                        let view = plugin.view();
                        let checked = pane_tabs.contains(&view);
                        pane_switch_row(
                            ("pop-pane-view", i),
                            checked,
                            self.panel_registry.label(view).into(),
                            ui,
                        )
                        .pr(px(10.0))
                        .flex()
                        .items_center()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_popovers();
                            this.select_dock_view(zone, pane_idx, view, cx);
                            cx.notify();
                        }))
                    },
                ))
                .with_animation(
                    ("pop-pane-anim", anim_seq),
                    Animation::new(Duration::from_millis(135))
                        .with_easing(|t| 1.0 - (1.0 - t).powi(4)),
                    move |el, delta| {
                        el.opacity(0.18 + 0.82 * delta)
                            .top(px(top_y + slide_dir * (1.0 - delta)))
                    },
                )
                .into_any_element(),
        )
    }

    fn monitor_interval_popover(
        &self,
        area: PopoverArea,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let PopoverArea {
            win_w,
            win_h,
            content_left,
            content_top,
            ..
        } = area;
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;

        let menu_h = create_select_menu_height_at_scale(3, window.scale_factor());
        let bounds = self.monitor_panel.read(&*cx).interval_bounds();
        let (left, width, top, actual_h, _) = if let Some(b) = bounds {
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
        let menu = self.monitor_panel.update(&mut *cx, |panel, pcx| {
            panel.render_interval_menu(ui, left, top, width, actual_h, pcx)
        });
        Some(menu.into_any_element())
    }

    fn sender_target_popover(
        &self,
        area: PopoverArea,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let PopoverArea {
            geom,
            win_w,
            win_h,
            content_left,
            content_top,
            ..
        } = area;
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;
        let anim_seq = self.menu_state.menu_anim_seq;

        let menu_h = create_select_menu_height_at_scale(
            term_sender::SenderTargetMode::ALL.len(),
            window.scale_factor(),
        );
        let target_bounds = self.sender_panel.read(&*cx).target_bounds();
        let (left_x, select_w, top_y, actual_h, opens_down) = if let Some(b) = target_bounds {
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
            let fallback_y = geom.footer_sender_panel.y + m.pane_title_height + 30.0;
            (fallback_x, 148.0, fallback_y, menu_h, true)
        };
        let slide_dir = if opens_down { -5.0_f32 } else { 5.0_f32 };
        let menu = self.sender_panel.update(&mut *cx, |panel, pcx| {
            panel.render_target_menu(
                ui, left_x, top_y, select_w, actual_h, menu_h, anim_seq, slide_dir, pcx,
            )
        });
        Some(menu.into_any_element())
    }
}
