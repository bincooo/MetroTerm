//! 浮动弹层的 GPUI 渲染。

use super::*;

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
            .when_some(self.active_popover, |el, pop| {
                if self.native_workbench_popup_open {
                    return el;
                }
                let anim_seq = self.menu_state.menu_anim_seq;
                match pop {
                    FloatingPopover::WindowMenu(idx) => {
                        let menu = [
                            (
                                "Show Window",
                                0_u8,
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
                        ];
                        // Leave room for the translated label and workspace shortcut together.
                        let menu_w = 220.0_f32;
                        let x = self.menu_state.window_menu_x - content_left;
                        let y = self.menu_state.window_menu_y - content_top;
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
                                                .text_size(term_ui::ui_text_size(11.5))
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
                                                .child(div().flex_1().child(i18n(label)))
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
                        let (x, y) = {
                            let pos = self.monitor_panel.read(&*cx).process_pos();
                            (pos.0 - content_left, pos.1 - content_top)
                        };
                        let menu = self.monitor_panel.update(&mut *cx, |panel, pcx| {
                            panel.render_process_menu(ui, x, y, 260.0, pcx)
                        });
                        el.child(menu)
                    }
                    FloatingPopover::ExplorerContext => {
                        let (x, y) = {
                            let pos = self.explorer_panel.read(&*cx).context_pos();
                            (pos.0 - content_left, pos.1 - content_top)
                        };
                        let menu = self.explorer_panel.update(&mut *cx, |panel, pcx| {
                            panel.render_context_menu(ui, x, y, 196.0, pcx)
                        });
                        el.child(menu)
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
                                    term_ui::create_menu_scroll_content(
                                        "terminal-text-menu-scroll",
                                    )
                                    .children(
                                        terminal_text_context_rows(selected, has_line)
                                            .into_iter()
                                            .map(|item| {
                                                let row = term_ui::create_icon_menu_row(
                                                    ("terminal-text-menu-item", item.action),
                                                    item.icon,
                                                    i18n(item.label),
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
                    FloatingPopover::SessionListContext => {
                        let valid =
                            self.session_panel
                                .read(&*cx)
                                .context_target()
                                .is_some_and(|target| {
                                    self.tabs.iter().any(|tab| tab.id.as_str() == target)
                                });
                        if !valid {
                            return el;
                        }
                        let (x, y) = {
                            let pos = self.session_panel.read(&*cx).context_pos();
                            (pos.0 - content_left, pos.1 - content_top)
                        };
                        let menu = self.session_panel.update(&mut *cx, |panel, pcx| {
                            panel.render_context_menu(ui, x, y, 220.0, pcx)
                        });
                        el.child(menu)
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
                                        let row = tab_menu_row(
                                            ("terminal-tab-menu-item", action),
                                            icon,
                                            label,
                                            hint,
                                            enabled,
                                            ui,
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
                                Self::popup_rect_for_bounds(
                                    b,
                                    content_left,
                                    content_top,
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
                            };
                        el.child(
                            term_ui::create_menu_panel("popover-terminal-more", ui)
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
                                                    this.activate_terminal_tab(idx, cx);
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
                        if !self.files_row_context_valid(&*cx) {
                            return el;
                        }
                        let menu_w = FILER_MENU_WIDTH;
                        let rows = self.files_row_context_menu_rows(&*cx);
                        let pos = self.files_panel.read(&*cx).row_context_pos();
                        let x = pos.0 - content_left;
                        let y = pos.1 - content_top;
                        let menu = self.files_panel.update(&mut *cx, |panel, pcx| {
                            panel.render_row_context_menu(ui, rows, x, y, menu_w, pcx)
                        });
                        el.child(menu)
                    }
                    FloatingPopover::FilerBlankContext => {
                        let menu = self.render_filer_more_popover_panel(
                            geom,
                            win_w,
                            win_h,
                            content_left,
                            content_top,
                            self.menu_state.menu_anim_seq,
                            window.scale_factor(),
                            cx,
                        );
                        el.child(menu)
                    }
                    FloatingPopover::FilerMore => {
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
                        el.child(menu)
                    }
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
                            Self::popup_rect_for_bounds(
                                b,
                                content_left,
                                content_top,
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
                            term_ui::create_menu_panel("popover-pane-settings", ui)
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
                                        .text_size(term_ui::ui_text_size(11.5))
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
                                                        this.status_message = "Panel split".into();
                                                        this.persist_workspaces(cx);
                                                    } else {
                                                        this.status_message =
                                                            "Not enough space to split the panel"
                                                                .into();
                                                    }
                                                    cx.notify();
                                                }))
                                        })
                                        .child(create_icon(
                                            IconName::Layout,
                                            14.0,
                                            to_hsla(if can_split { ui.muted } else { ui.faint }),
                                        ))
                                        .child(i18n("Split"))
                                })
                                .child(create_menu_separator(ui))
                                .children(
                                    self.panel_registry.switcher().into_iter().enumerate().map(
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
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    this.close_popovers();
                                                    this.select_dock_view(zone, pane_idx, view, cx);
                                                    cx.notify();
                                                }),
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
                        el.child(menu)
                    }
                    FloatingPopover::SenderTarget => {
                        let menu_h = create_select_menu_height_at_scale(
                            term_sender::SenderTargetMode::ALL.len(),
                            window.scale_factor(),
                        );
                        let target_bounds = self.sender_panel.read(&*cx).target_bounds();
                        let (left_x, select_w, top_y, actual_h, opens_down) =
                            if let Some(b) = target_bounds {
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
                        let slide_dir = if opens_down { -5.0_f32 } else { 5.0_f32 };
                        let menu = self.sender_panel.update(&mut *cx, |panel, pcx| {
                            panel.render_target_menu(
                                ui, left_x, top_y, select_w, actual_h, menu_h, anim_seq, slide_dir,
                                pcx,
                            )
                        });
                        el.child(menu)
                    }
                }
            })
    }
}
