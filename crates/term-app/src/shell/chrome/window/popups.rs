//! 原生弹出窗口的 GPUI 渲染：顶部菜单、工作台弹层与对话框下拉弹层。

use super::*;

impl Render for NativeTopMenuWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let inset = term_ui::METRO_COMPACT_SHADOW_INSET;
        set_shadow_input_region(window, inset, inset, inset, inset);
        let Some(wb) = self.workbench.upgrade() else {
            window.remove_window();
            return div().into_any_element();
        };
        let state = wb.read(cx);
        if state.menu_state.open_menu != Some(self.menu)
            || state.menu_state.menu_anim_seq != self.generation
            || self.submenu.is_some_and(|(id, generation)| {
                state.menu_state.open_submenu.map(|v| v.0) != Some(id)
                    || state.menu_state.native_submenu_generation != generation
            })
        {
            window.remove_window();
            return div().into_any_element();
        }
        wb.update(cx, |wb, wcx| {
            let ui = &wb.theme.ui;
            let rows = self.submenu.map_or_else(
                || wb.build_top_menu_rows(self.menu, &*wcx),
                |(id, _)| wb.build_submenu_rows(id, &*wcx),
            );
            let session_main = self.menu == TopMenu::Session && self.submenu.is_none();
            let mut cursor = MENU_PANEL_PADDING + 1.0;
            let elements: Vec<AnyElement> = rows
                .into_iter()
                .map(|row| match row {
                    TopMenuRow::Separator => {
                        cursor += MENU_SEPARATOR_HEIGHT;
                        create_menu_separator(ui).into_any_element()
                    }
                    TopMenuRow::Item {
                        code,
                        icon,
                        checked,
                        label,
                        shortcut,
                        submenu,
                        disabled,
                    } => {
                        let y = cursor;
                        cursor += MENU_ROW_HEIGHT;
                        wb.render_menu_row_element(
                            if session_main {
                                "session-menu-item"
                            } else if self.submenu.is_none() {
                                "top-menu-item"
                            } else {
                                "native-top-submenu-item"
                            },
                            code,
                            icon,
                            checked,
                            label,
                            shortcut,
                            submenu,
                            y,
                            0.0,
                            disabled,
                            Some(self.parent_window),
                            wcx,
                        )
                        .into_any_element()
                    }
                })
                .collect();
            let panel = native_menu_panel("native-top-menu", ui, window).child(
                term_ui::create_menu_scroll_content("native-top-menu-scroll").children(elements),
            );
            if self.submenu.is_some() {
                div()
                    .size_full()
                    // Start the transparent surface at the parent row's right edge:
                    // the left inset shows the fade without stealing the parent's input.
                    .p(px(term_ui::METRO_COMPACT_SHADOW_INSET))
                    .child(panel.shadow(term_ui::create_compact_menu_shadow(ui)))
                    .into_any_element()
            } else {
                div()
                    .id("native-top-shadow-surface")
                    .on_mouse_down(
                        MouseButton::Left,
                        dismiss_compact_shadow_click(self.parent_window, self.generation),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        dismiss_compact_shadow_click(self.parent_window, self.generation),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        dismiss_compact_shadow_click(self.parent_window, self.generation),
                    )
                    .size_full()
                    .p(px(term_ui::METRO_COMPACT_SHADOW_INSET))
                    .child(panel.shadow(term_ui::create_compact_menu_shadow(ui)))
                    .into_any_element()
            }
        })
    }
}

impl WorkbenchNativePopupWindow {
    fn render_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(workbench) = self.workbench.upgrade() else {
            window.remove_window();
            return div().into_any_element();
        };
        if workbench.read(cx).active_popover != Some(self.kind)
            || workbench.read(cx).menu_state.menu_anim_seq != self.generation
        {
            window.remove_window();
            return div().into_any_element();
        }
        if let FloatingPopover::WindowMenu(idx) = self.kind {
            let parent_window = self.parent_window;
            let generation = self.generation;
            return workbench.update(cx, |wb, wcx| {
                let ui = &wb.theme.ui;
                let rows = [
                    (
                        "Show Window",
                        0,
                        idx != wb.current_window,
                        Some(IconName::Layout),
                    ),
                    ("Rename Window…", 1, true, Some(IconName::Rename)),
                    ("Move left", 2, idx > 0, None),
                    ("Move right", 3, idx + 1 < wb.windows.len(), None),
                    ("New Window", 4, true, Some(IconName::Plus)),
                    (
                        "Close Window",
                        5,
                        wb.windows.len() > 1,
                        Some(IconName::Close),
                    ),
                ];
                native_menu_panel("native-window-menu", ui, window)
                    .children(rows.into_iter().map(|(label, action, enabled, icon)| {
                        let row = create_menu_row(
                            ("native-window-item", action as usize),
                            gpui::transparent_black(),
                        )
                        .gap(px(8.0))
                        .text_size(term_ui::ui_text_size(11.5))
                        .text_color(to_hsla(if enabled { ui.ink } else { ui.muted }))
                        .when(enabled, |el| {
                            el.cursor_pointer()
                                .hover(|s| s.bg(to_hsla(ui.menu_hover)))
                                .on_click(wcx.listener(move |_, _, _, cx| {
                                    cx.defer(defer_popover_action(
                                        parent_window,
                                        generation,
                                        FloatingPopover::WindowMenu(idx),
                                        move |wb, window, cx| {
                                            if idx >= wb.windows.len() {
                                                return;
                                            }
                                            wb.close_popovers();
                                            match action {
                                                0 => wb.switch_window(idx, window, cx),
                                                1 => wb.ask_window_dialog(
                                                    WindowDialog::Rename(idx),
                                                    window,
                                                    cx,
                                                ),
                                                2 => wb.move_window(idx, -1, cx),
                                                3 => wb.move_window(idx, 1, cx),
                                                4 => wb.new_window(window, cx),
                                                5 => wb.ask_window_dialog(
                                                    WindowDialog::Close(idx),
                                                    window,
                                                    cx,
                                                ),
                                                _ => {}
                                            }
                                            cx.notify();
                                        },
                                    ));
                                }))
                        })
                        .child(
                            div()
                                .w(px(16.0))
                                .flex_shrink_0()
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
                        });
                        div()
                            .flex()
                            .flex_col()
                            .when(action == 2 || action == 4, |el| {
                                el.child(create_menu_separator(ui))
                            })
                            .child(row)
                    }))
                    .into_any_element()
            });
        }
        if self.kind == FloatingPopover::TerminalMore {
            let parent_window = self.parent_window;
            let generation = self.generation;
            return workbench.update(cx, |wb, wcx| {
                let ui = &wb.theme.ui;
                let is_split = wb
                    .terminal_split
                    .as_ref()
                    .is_some_and(|tree| tree.leaf_count() > 1);
                let mut rows: Vec<(usize, Option<IconName>, &'static str, &'static str)> = vec![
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
                if is_split {
                    rows.push((3, None, "Zoom Pane", "Ctrl+B z"));
                    rows.push((4, None, "Close Pane", "Ctrl+B x"));
                } else {
                    rows.push((2, None, "Close all tabs", ""));
                }
                native_menu_panel("native-terminal-more", ui, window)
                    .children(rows.into_iter().map(|(action, icon, label, hint)| {
                        let row = create_menu_row(
                            ("native-terminal-more-item", action),
                            gpui::transparent_black(),
                        )
                        .gap(px(8.0))
                        .pr(px(10.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(to_hsla(ui.menu_hover)))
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
                                .text_size(term_ui::ui_text_size(12.0))
                                .text_color(to_hsla(ui.ink))
                                .child(i18n(label)),
                        )
                        .child(
                            div()
                                .text_size(term_ui::ui_text_size(11.0))
                                .text_color(to_hsla(ui.muted))
                                .child(hint),
                        )
                        .on_click(wcx.listener(move |_, _, _, cx| {
                            cx.defer(defer_popover_action(
                                parent_window,
                                generation,
                                FloatingPopover::TerminalMore,
                                move |wb, window, cx| {
                                    let target = wb.terminal_more_target.clone();
                                    wb.close_popovers();
                                    if action == 2 || action == 4 {
                                        let ids = target
                                            .as_ref()
                                            .and_then(|id| {
                                                wb.terminal_split
                                                    .as_ref()
                                                    .and_then(|tree| tree.group(id))
                                            })
                                            .unwrap_or_default();
                                        wb.request_close_tabs(ids, window, cx);
                                    } else if let Some(idx) = target
                                        .and_then(|id| wb.tabs.iter().position(|tab| tab.id == id))
                                    {
                                        wb.activate_terminal_tab(idx, cx);
                                        if action == 3 {
                                            wb.run_tmux_command("z", false, false, window, cx);
                                        } else {
                                            wb.split_terminal(action == 1, window, cx);
                                        }
                                    }
                                    cx.notify();
                                },
                            ));
                        }));
                        div()
                            .flex()
                            .flex_col()
                            .when(action == 2 || action == 4, |el| {
                                el.child(create_menu_separator(ui))
                            })
                            .child(row)
                    }))
                    .into_any_element()
            });
        }
        if self.kind == FloatingPopover::FilerBlankContext {
            let parent_window = self.parent_window;
            let generation = self.generation;
            return workbench.update(cx, |wb, wcx| {
                let ui = &wb.theme.ui;
                let rows = wb.filer_more_menu_rows(&*wcx);
                let panel = wb.files_panel.clone();
                native_menu_panel("native-filer-blank", ui, window)
                    .children(rows.into_iter().map(|row_def| {
                        let FilerMenuRow {
                            action,
                            id,
                            icon,
                            label,
                            hint,
                            enabled,
                            separator_before,
                        } = row_def;
                        let panel = panel.clone();
                        let row = Workbench::filer_menu_item(id, icon, label, hint, enabled, ui)
                            .when(enabled, |el| {
                                el.on_click(wcx.listener(move |_, _, _, cx| {
                                    cx.defer(defer_filer_panel_action(
                                        parent_window,
                                        generation,
                                        FloatingPopover::FilerBlankContext,
                                        panel.clone(),
                                        move |panel, window, pcx| {
                                            panel.handle_filer_more_action(action, window, pcx);
                                        },
                                    ));
                                }))
                            });
                        div()
                            .flex()
                            .flex_col()
                            .when(separator_before, |el| el.child(create_menu_separator(ui)))
                            .child(row)
                    }))
                    .into_any_element()
            });
        }
        if self.kind == FloatingPopover::FilerMore {
            let parent_window = self.parent_window;
            let generation = self.generation;
            return workbench.update(cx, |wb, wcx| {
                let ui = &wb.theme.ui;
                let rows = wb.filer_more_menu_rows(&*wcx);
                let panel = wb.files_panel.clone();
                native_menu_panel("native-filer-more", ui, window)
                    .children(rows.into_iter().map(|row_def| {
                        let FilerMenuRow {
                            action,
                            id,
                            icon,
                            label,
                            hint,
                            enabled,
                            separator_before,
                        } = row_def;
                        let panel = panel.clone();
                        let row = Workbench::filer_menu_item(id, icon, label, hint, enabled, ui)
                            .when(enabled, |el| {
                                el.on_click(wcx.listener(move |_, _, _, cx| {
                                    cx.defer(defer_filer_panel_action(
                                        parent_window,
                                        generation,
                                        FloatingPopover::FilerMore,
                                        panel.clone(),
                                        move |panel, window, pcx| {
                                            panel.handle_filer_more_action(action, window, pcx);
                                        },
                                    ));
                                }))
                            });
                        div()
                            .flex()
                            .flex_col()
                            .when(separator_before, |el| el.child(create_menu_separator(ui)))
                            .child(row)
                    }))
                    .into_any_element()
            });
        }
        if self.kind == FloatingPopover::ExplorerContext {
            let parent_window = self.parent_window;
            let generation = self.generation;
            return workbench.update(cx, |wb, wcx| {
                let Some(target) = wb.explorer_panel.read(&*wcx).context_target().cloned() else {
                    return div().into_any_element();
                };
                let ui = wb.theme.ui;
                let favorite = match &target {
                    ExplorerTarget::Profile(id) => {
                        wb.explorer_panel.read(&*wcx).profile_is_favorite(id)
                    }
                    ExplorerTarget::Folder(_) => false,
                };
                let items = term_explorer::context_menu_rows(&target, favorite);
                native_menu_panel("native-explorer-context", &ui, window)
                    .children(items.into_iter().map(|(icon, label, action)| {
                        if let Some(icon) = icon {
                            let target = target.clone();
                            create_menu_row(
                                ("native-explorer-item", action as usize),
                                gpui::transparent_black(),
                            )
                            .gap(px(8.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(to_hsla(ui.menu_hover)))
                            .text_size(term_ui::ui_text_size(11.5))
                            .text_color(to_hsla(ui.ink))
                            .child(create_icon(icon, 14.0, to_hsla(ui.muted)))
                            .child(i18n(label))
                            .on_click(wcx.listener(move |_, _, _, cx| {
                                let target = target.clone();
                                cx.defer(defer_popover_action(
                                    parent_window,
                                    generation,
                                    FloatingPopover::ExplorerContext,
                                    move |wb, window, cx| {
                                        let panel = wb.explorer_panel.clone();
                                        window.defer(cx, move |window, app| {
                                            panel.update(app, |panel, pcx| {
                                                panel.handle_menu_action(
                                                    target, action, window, pcx,
                                                );
                                            });
                                        });
                                    },
                                ));
                            }))
                            .into_any_element()
                        } else {
                            create_menu_separator(&ui).into_any_element()
                        }
                    }))
                    .into_any_element()
            });
        }
        if self.kind == FloatingPopover::TerminalTextContext {
            let parent_window = self.parent_window;
            let generation = self.generation;
            return workbench.update(cx, |wb, wcx| {
                let Some(tab) = wb
                    .terminal_context_target
                    .as_ref()
                    .and_then(|id| wb.tabs.iter().find(|tab| &tab.id == id))
                else {
                    return div().into_any_element();
                };
                let view = tab.primary_view.read(wcx);
                let selected = view.has_selection();
                let has_line = view.context_line.is_some();
                let ui = &wb.theme.ui;
                native_menu_panel("native-terminal-text-context", ui, window)
                    .child(
                        term_ui::create_menu_scroll_content("native-terminal-text-scroll")
                            .children(
                                terminal_text_context_rows(selected, has_line)
                                    .into_iter()
                                    .map(|item| {
                                        let row = term_ui::create_icon_menu_row(
                                            ("native-terminal-text-item", item.action),
                                            item.icon,
                                            i18n(item.label),
                                            item.hint,
                                            item.enabled,
                                            ui,
                                        )
                                        .when(
                                            item.enabled,
                                            |el| {
                                                el.on_click(wcx.listener(move |_, _, _, cx| {
                                                    cx.defer(defer_popover_action(
                                                        parent_window,
                                                        generation,
                                                        FloatingPopover::TerminalTextContext,
                                                        move |wb, window, cx| {
                                                            wb.handle_terminal_text_context_action(
                                                                item.action,
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    ));
                                                }))
                                            },
                                        );
                                        div()
                                            .flex()
                                            .flex_col()
                                            .when(item.separator_before, |el| {
                                                el.child(create_menu_separator(ui))
                                            })
                                            .child(row)
                                    }),
                            ),
                    )
                    .into_any_element()
            });
        }
        if self.kind == FloatingPopover::SessionListContext {
            let parent_window = self.parent_window;
            let generation = self.generation;
            return workbench.update(cx, |wb, wcx| {
                let Some(target) = wb
                    .session_panel
                    .read(&*wcx)
                    .context_target()
                    .map(str::to_owned)
                else {
                    return div().into_any_element();
                };
                if !wb.tabs.iter().any(|tab| tab.id == target) {
                    return div().into_any_element();
                }
                let ui = wb.theme.ui;
                let rows = term_session::context_menu_rows();
                native_menu_panel("native-session-list", &ui, window)
                    .children(rows.into_iter().map(
                        |(action, icon, label, hint, separator_before)| {
                            let target = target.clone();
                            let row = tab_menu_row(
                                ("native-session-item", action),
                                icon,
                                label,
                                hint,
                                true,
                                &ui,
                            )
                            .on_click(wcx.listener(
                                move |_, _, _, cx| {
                                    let target = target.clone();
                                    cx.defer(defer_popover_action(
                                        parent_window,
                                        generation,
                                        FloatingPopover::SessionListContext,
                                        move |wb, window, cx| {
                                            let panel = wb.session_panel.clone();
                                            window.defer(cx, move |window, app| {
                                                panel.update(app, |panel, pcx| {
                                                    panel.handle_menu_action(
                                                        &target, action, window, pcx,
                                                    );
                                                });
                                            });
                                        },
                                    ));
                                },
                            ));
                            div()
                                .flex()
                                .flex_col()
                                .when(separator_before, |el| el.child(create_menu_separator(&ui)))
                                .child(row)
                        },
                    ))
                    .into_any_element()
            });
        }
        if self.kind == FloatingPopover::TerminalTabContext {
            let parent_window = self.parent_window;
            let generation = self.generation;
            return workbench.update(cx, |wb, wcx| {
                let Some(target) = wb.terminal_context_target.as_ref() else {
                    return div().into_any_element();
                };
                let Some(tab) = wb.tabs.iter().find(|tab| &tab.id == target) else {
                    return div().into_any_element();
                };
                let can_move = wb
                    .terminal_split
                    .as_ref()
                    .and_then(|tree| tree.group(target))
                    .unwrap_or_default()
                    .len()
                    > 1;
                let can_restore = tab.title != tab.default_title;
                let ui = &wb.theme.ui;
                let rows = terminal_tab_context_rows(can_restore, can_move);
                native_menu_panel("native-tab-context", ui, window)
                    .children(
                        rows.into_iter()
                            .map(|(action, icon, label, hint, enabled)| {
                                let row = tab_menu_row(
                                    ("native-tab-item", action),
                                    icon,
                                    label,
                                    hint,
                                    enabled,
                                    ui,
                                )
                                .when(enabled, |el| {
                                    el.on_click(wcx.listener(move |_, _, _, cx| {
                                        cx.defer(defer_popover_action(
                                            parent_window,
                                            generation,
                                            FloatingPopover::TerminalTabContext,
                                            move |wb, window, cx| {
                                                wb.handle_terminal_tab_context_action(
                                                    action, window, cx,
                                                );
                                            },
                                        ));
                                    }))
                                });
                                div()
                                    .flex()
                                    .flex_col()
                                    .when(matches!(action, 2 | 5 | 7), |el| {
                                        el.child(create_menu_separator(ui))
                                    })
                                    .child(row)
                            }),
                    )
                    .into_any_element()
            });
        }
        if let FloatingPopover::PaneSettings(zone, pane_idx) = self.kind {
            return workbench.update(cx, |wb, wcx| {
                let ui = &wb.theme.ui;
                let minimum = 2.0 * 85.0 + wb.theme.metrics.splitter_hairline;
                let can_split = wb
                    .pane_split_spans
                    .borrow()
                    .get(&(zone, pane_idx))
                    .is_some_and(|span| *span >= minimum);
                let tabs = wb
                    .dock_panes
                    .panes(zone)
                    .get(pane_idx)
                    .map(|p| p.open_tabs.clone())
                    .unwrap_or_default();
                native_menu_panel("native-pane-settings", ui, window)
                    .child(
                        create_menu_row("native-pane-split", gpui::transparent_black())
                            .gap(px(8.0))
                            .text_size(term_ui::ui_text_size(11.5))
                            .text_color(to_hsla(if can_split { ui.ink } else { ui.faint }))
                            .when(can_split, |el| {
                                el.cursor_pointer()
                                    .hover(|s| s.bg(to_hsla(ui.menu_hover)))
                                    .on_click(wcx.listener(move |wb, _, _, cx| {
                                        wb.close_popovers();
                                        let fits = wb
                                            .pane_split_spans
                                            .borrow()
                                            .get(&(zone, pane_idx))
                                            .is_some_and(|span| *span >= minimum);
                                        if fits && wb.dock_panes.split_pane(zone, pane_idx) {
                                            wb.status_message = "Panel split".into();
                                            wb.persist_workspaces(cx);
                                        } else {
                                            wb.status_message =
                                                "Not enough space to split the panel".into();
                                        }
                                        cx.notify();
                                    }))
                            })
                            .child(create_icon(
                                IconName::Layout,
                                14.0,
                                to_hsla(if can_split { ui.muted } else { ui.faint }),
                            ))
                            .child(i18n("Split")),
                    )
                    .child(create_menu_separator(ui))
                    .children(wb.panel_registry.switcher().into_iter().enumerate().map(
                        |(i, plugin)| {
                            let view = plugin.view();
                            let checked = tabs.contains(&view);
                            pane_switch_row(
                                ("native-pane-view", i),
                                checked,
                                wb.panel_registry.label(view).into(),
                                ui,
                            )
                            .on_click(wcx.listener(
                                move |wb, _, _, cx| {
                                    wb.close_popovers();
                                    wb.select_dock_view(zone, pane_idx, view, cx);
                                    cx.notify();
                                },
                            ))
                        },
                    ))
                    .into_any_element()
            });
        }
        if self.kind == FloatingPopover::MonitorProcessContext {
            let parent_window = self.parent_window;
            let generation = self.generation;
            return workbench.update(cx, |wb, wcx| {
                let ui = wb.theme.ui;
                let rows = term_monitor::context_menu_rows();
                let target = wb.monitor_panel.read(&*wcx).process_target().cloned();
                native_menu_panel("native-monitor-process-menu", &ui, window)
                    .children(rows.into_iter().enumerate().map(
                        |(i, (icon, label, hint, action))| {
                            div()
                                .flex()
                                .flex_col()
                                .when(i == 2, |el| el.child(create_menu_separator(&ui)))
                                .child(
                                    Workbench::filer_menu_item(
                                        match i {
                                            0 => "native-monitor-stop",
                                            1 => "native-monitor-kill",
                                            2 => "native-monitor-copy-pid",
                                            3 => "native-monitor-copy-name",
                                            _ => "native-monitor-copy-command",
                                        },
                                        icon,
                                        label,
                                        hint,
                                        action.permitted(target.as_ref()),
                                        &ui,
                                    )
                                    .on_click(wcx.listener(
                                        move |_, _, _, cx| {
                                            cx.defer(defer_popover_action(
                                                parent_window,
                                                generation,
                                                FloatingPopover::MonitorProcessContext,
                                                move |wb, window, cx| {
                                                    wb.monitor_process_action(action, window, cx);
                                                },
                                            ));
                                        },
                                    )),
                                )
                        },
                    ))
                    .into_any_element()
            });
        }
        if self.kind == FloatingPopover::FilerRowContext {
            let parent_window = self.parent_window;
            let generation = self.generation;
            return workbench.update(cx, |wb, wcx| {
                let valid = wb.files_row_context_valid(&*wcx);
                if !valid {
                    wb.close_popovers();
                    wcx.notify();
                    return div().into_any_element();
                }
                let ui = &wb.theme.ui;
                let rows = wb.files_row_context_menu_rows(&*wcx);
                let panel = wb.files_panel.clone();
                native_menu_panel("native-filer-row-menu", ui, window)
                    .children(rows.into_iter().map(
                        |FilerMenuRow {
                             action,
                             id: _,
                             icon,
                             label,
                             hint,
                             enabled,
                             separator_before,
                         }| {
                            let panel = panel.clone();
                            let row = filer_context_row(
                                ("native-filer-context-item", action),
                                icon,
                                i18n(label),
                                hint,
                                enabled,
                                ui,
                            )
                            .when(enabled, |el| {
                                el.on_click(wcx.listener(move |_, _, _, cx| {
                                    cx.defer(defer_filer_panel_action(
                                        parent_window,
                                        generation,
                                        FloatingPopover::FilerRowContext,
                                        panel.clone(),
                                        move |panel, window, pcx| {
                                            panel.handle_filer_row_context_action(
                                                action, window, pcx,
                                            );
                                        },
                                    ));
                                }))
                            });
                            div()
                                .flex()
                                .flex_col()
                                .when(separator_before, |el| el.child(create_menu_separator(ui)))
                                .child(row)
                        },
                    ))
                    .into_any_element()
            });
        }
        let (ui, rows) = workbench.update(cx, |wb, wcx| {
            let ui = wb.theme.ui;
            let rows: Vec<AnyElement> = match self.kind {
                FloatingPopover::SenderTarget => wb
                    .sender_panel
                    .read(&*wcx)
                    .target_options()
                    .into_iter()
                    .enumerate()
                    .map(|(i, (mode, selected, label))| {
                        create_select_option(("native-sender-target", i), &ui, selected)
                            .on_click(wcx.listener(move |wb, _, _, cx| {
                                wb.sender_panel
                                    .update(cx, |panel, pcx| panel.set_target_mode(mode, pcx));
                                wb.close_popovers();
                                cx.notify();
                            }))
                            .child(create_select_value(i18n(label)))
                            .into_any_element()
                    })
                    .collect(),
                FloatingPopover::MonitorInterval => {
                    let current = wb.monitor_interval(&*wcx);
                    [1u64, 2, 5]
                        .into_iter()
                        .enumerate()
                        .map(|(i, secs)| {
                            create_select_option(
                                ("native-monitor-interval", i),
                                &ui,
                                current == secs,
                            )
                            .on_click(wcx.listener(move |wb, _, _, cx| {
                                wb.set_monitor_interval(secs, cx);
                                wb.close_popovers();
                                cx.notify();
                            }))
                            .child(create_select_value(i18n_args(
                                "{secs} s",
                                &[("secs", &secs.to_string())],
                            )))
                            .into_any_element()
                        })
                        .collect()
                }
                _ => Vec::new(),
            };
            (ui, rows)
        });
        let overflow = create_select_menu_height_at_scale(rows.len(), window.scale_factor())
            > f32::from(window.viewport_size().height) + 0.5;
        create_select_menu("workbench-native-select", &ui)
            .size_full()
            .font_family(Workbench::ui_font_family(window))
            .child(create_select_scroll_area(
                "workbench-select-list",
                rows,
                &self.select_scroll,
                &ui,
                overflow,
            ))
            .into_any_element()
    }
}

impl Render for WorkbenchNativePopupWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_context = is_context_popup(self.kind);
        if is_context {
            let inset = term_ui::METRO_COMPACT_SHADOW_INSET;
            set_shadow_input_region(window, inset, inset, inset, inset);
        }
        let ui = self.workbench.upgrade().and_then(|wb| {
            let state = wb.read(cx);
            (state.active_popover == Some(self.kind)
                && state.menu_state.menu_anim_seq == self.generation)
                .then_some(state.theme.ui)
        });
        let panel = self.render_panel(window, cx);
        if let Some(ui) = ui.filter(|_| is_context) {
            div()
                .id("native-context-shadow-surface")
                .on_mouse_down(
                    MouseButton::Left,
                    dismiss_compact_shadow_click(self.parent_window, self.generation),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    dismiss_compact_shadow_click(self.parent_window, self.generation),
                )
                .on_mouse_down(
                    MouseButton::Middle,
                    dismiss_compact_shadow_click(self.parent_window, self.generation),
                )
                .size_full()
                .p(px(term_ui::METRO_COMPACT_SHADOW_INSET))
                .child(
                    div()
                        .size_full()
                        .shadow(term_ui::create_compact_popup_shadow(&ui))
                        .child(panel),
                )
                .into_any_element()
        } else {
            panel
        }
    }
}

impl Render for DialogSelectPopupWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(dialog) = self.dialog.upgrade() else {
            window.remove_window();
            return div().into_any_element();
        };
        let parent = dialog.read(cx);
        let wb = parent.workbench.read(cx);
        if wb.dialog_state.native_confirmation_open || wb.layout.active_modal != Some(parent.modal)
        {
            window.remove_window();
            return div().into_any_element();
        }
        let open = match self.kind {
            DialogSelectPopup::Folder => {
                dialog.read(cx).session_popup == Some(SessionPopup::Folder)
            }
            DialogSelectPopup::Shell => dialog.read(cx).session_popup == Some(SessionPopup::Shell),
            DialogSelectPopup::Term => dialog.read(cx).session_popup == Some(SessionPopup::Term),
            DialogSelectPopup::LogLevel => dialog.read(cx).workbench.read(cx).log_level_open,
            DialogSelectPopup::AgentSound => dialog.read(cx).agent_sound_select_open,
            DialogSelectPopup::TunnelSession => dialog.read(cx).tunnel_session_select_open,
            DialogSelectPopup::TerminalColors => dialog.read(cx).terminal_colors_select_open,
            DialogSelectPopup::TerminalFont => dialog.read(cx).workbench.read(cx).font_select_open,
            DialogSelectPopup::UiFont => dialog.read(cx).workbench.read(cx).ui_font_select_open,
            DialogSelectPopup::AuthMethod => dialog.read(cx).auth_method_select_open,
            DialogSelectPopup::ProxyKind => dialog.read(cx).proxy_kind_select_open,
            DialogSelectPopup::JumpProfile => dialog.read(cx).jump_profile_select_open,
            DialogSelectPopup::JumpAuth => dialog.read(cx).jump_auth_select_open,
        };
        if !open {
            window.remove_window();
            return div().into_any_element();
        }
        let (ui, rows) = dialog.update(cx, |dlg, dcx| {
            let wb = dlg.workbench.read(dcx);
            let ui = wb.theme.ui;
            let rows: Vec<AnyElement> = match self.kind {
                DialogSelectPopup::Folder => {
                    let selected = wb.draft_state.draft_parent_folder.clone();
                    let rows = wb.explorer_picker_rows(&*dcx, &dlg.folder_picker_folded);
                    rows.into_iter()
                        .map(|row| {
                            let is_selected = row.id == selected;
                            dlg.render_folder_picker_row(row, is_selected, &ui, dcx)
                                .into_any_element()
                        })
                        .collect()
                }
                DialogSelectPopup::Shell => {
                    let selected = wb.draft_state.draft_session_host.clone();
                    let mut choices =
                        vec![(String::new(), i18n("Default shell ($SHELL)").to_owned())];
                    choices.extend(
                        available_local_shells()
                            .into_iter()
                            .map(|path| (path.clone(), path)),
                    );
                    choices
                        .into_iter()
                        .enumerate()
                        .map(|(i, (value, label))| {
                            create_select_option(("native-shell-option", i), &ui, selected == value)
                                .on_click(dcx.listener(move |dlg, _, _, dcx| {
                                    dlg.session_popup = None;
                                    let value = value.clone();
                                    dlg.workbench.update(dcx, |wb, wcx| {
                                        wb.draft_state.draft_session_host = value;
                                        wb.active_input = ActiveTextInput::None;
                                        wcx.notify();
                                    });
                                    dcx.notify();
                                    dcx.stop_propagation();
                                }))
                                .child(create_select_value(label))
                                .into_any_element()
                        })
                        .collect()
                }
                DialogSelectPopup::Term => {
                    let selected = wb.draft_state.draft_session_term.clone();
                    let mut choices =
                        vec![(String::new(), i18n("Default (xterm-256color)").to_owned())];
                    choices.extend(
                        TERM_CHOICES
                            .iter()
                            .map(|term| ((*term).to_owned(), (*term).to_owned())),
                    );
                    choices
                        .into_iter()
                        .enumerate()
                        .map(|(i, (value, label))| {
                            create_select_option(("native-term-option", i), &ui, selected == value)
                                .on_click(dcx.listener(move |dlg, _, _, dcx| {
                                    dlg.session_popup = None;
                                    let value = value.clone();
                                    dlg.workbench.update(dcx, |wb, wcx| {
                                        wb.draft_state.draft_session_term = value;
                                        wb.active_input = ActiveTextInput::None;
                                        wcx.notify();
                                    });
                                    dcx.notify();
                                    dcx.stop_propagation();
                                }))
                                .child(create_select_value(label))
                                .into_any_element()
                        })
                        .collect()
                }
                DialogSelectPopup::LogLevel => {
                    let selected = wb.log_draft.level;
                    LogLevel::ALL
                        .into_iter()
                        .enumerate()
                        .map(|(i, level)| {
                            create_select_option(("native-log-option", i), &ui, selected == level)
                                .on_click(dcx.listener(move |dlg, _, _, dcx| {
                                    dlg.workbench.update(dcx, |wb, wcx| {
                                        wb.log_draft.level = level;
                                        wb.log_level_open = false;
                                        wcx.notify();
                                    });
                                    dcx.notify();
                                    dcx.stop_propagation();
                                }))
                                .child(create_select_value(level.label()))
                                .when(selected == level, |el| el.child("✓"))
                                .into_any_element()
                        })
                        .collect()
                }
                DialogSelectPopup::AgentSound => {
                    let selected = if wb.preferences_draft.agent_sound
                        == crate::shell::agent::AgentSound::Off
                    {
                        wb.preferences_draft.agent_sound_choice
                    } else {
                        wb.preferences_draft.agent_sound
                    };
                    crate::shell::agent::AgentSound::SELECTABLE
                        .into_iter()
                        .enumerate()
                        .map(|(i, sound)| {
                            create_select_option(
                                ("native-agent-sound-option", i),
                                &ui,
                                sound == selected || i == dlg.agent_sound_highlight,
                            )
                            .on_click(dcx.listener(move |dlg, _, _, dcx| {
                                dlg.agent_sound_select_open = false;
                                dlg.agent_sound_error.clear();
                                dlg.workbench.update(dcx, |wb, wcx| {
                                    wb.preferences_draft.agent_sound_choice = sound;
                                    if wb.preferences_draft.agent_sound
                                        != crate::shell::agent::AgentSound::Off
                                    {
                                        wb.preferences_draft.agent_sound = sound;
                                    }
                                    wcx.notify();
                                });
                                dcx.notify();
                                dcx.stop_propagation();
                            }))
                            .child(create_select_value(i18n(sound.label())))
                            .into_any_element()
                        })
                        .collect()
                }
                DialogSelectPopup::TunnelSession => {
                    let ssh_tabs: Vec<(String, String)> = wb
                        .tabs
                        .iter()
                        .filter(|tab| tab.profile.transport == TransportKind::Ssh)
                        .map(|tab| (tab.id.clone(), tab.title.clone()))
                        .collect();
                    let selected = wb
                        .tunnels_panel
                        .read(&*dcx)
                        .draft()
                        .session_tab
                        .clone()
                        .or_else(|| {
                            wb.tabs
                                .get(wb.active_tab_idx)
                                .filter(|tab| tab.profile.transport == TransportKind::Ssh)
                                .map(|tab| tab.id.clone())
                        });
                    ssh_tabs
                        .into_iter()
                        .enumerate()
                        .map(|(row, (id, title))| {
                            let is_selected = selected.as_ref() == Some(&id);
                            create_select_option(
                                ("native-tunnel-session-option", row),
                                &ui,
                                is_selected || row == dlg.tunnel_session_highlight,
                            )
                            .on_click(dcx.listener(move |dlg, _, _, dcx| {
                                dlg.tunnel_session_select_open = false;
                                dlg.workbench.update(dcx, |wb, wcx| {
                                    wb.tunnels_panel.update(wcx, |panel, pcx| {
                                        panel.draft_mut().session_tab = Some(id.clone());
                                        pcx.notify();
                                    });
                                    wcx.notify();
                                });
                                dcx.notify();
                                dcx.stop_propagation();
                            }))
                            .child(create_select_value(title))
                            .into_any_element()
                        })
                        .collect()
                }
                DialogSelectPopup::TerminalColors => dlg
                    .terminal_theme_choices
                    .clone()
                    .into_iter()
                    .enumerate()
                    .map(|(i, choice)| {
                        let preview = choice.scheme.clone();
                        let invalid = choice.error.is_some();
                        create_select_option(
                            ("native-terminal-color-option", i),
                            &ui,
                            i == dlg.terminal_colors_highlight,
                        )
                        .gap(px(8.0))
                        .on_click(dcx.listener(move |dlg, _, _, dcx| {
                            dlg.select_terminal_colors(i, dcx);
                            dcx.stop_propagation();
                        }))
                        .child(create_select_value(choice.label))
                        .when(invalid, |el| {
                            el.child(
                                div()
                                    .text_size(term_ui::ui_text_size(10.0))
                                    .text_color(to_hsla(ui.muted))
                                    .child(i18n("Invalid or missing")),
                            )
                        })
                        .when_some(preview, |el, scheme| {
                            el.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .px(px(4.0))
                                    .h(px(17.0))
                                    .bg(to_hsla(scheme.background))
                                    .child(
                                        div()
                                            .text_size(term_ui::ui_text_size(10.0))
                                            .text_color(to_hsla(scheme.foreground))
                                            .child("Aa"),
                                    )
                                    .children(scheme.ansi.into_iter().take(8).map(|color| {
                                        div().w(px(6.0)).h(px(9.0)).bg(to_hsla(color))
                                    })),
                            )
                        })
                        .into_any_element()
                    })
                    .collect(),
                DialogSelectPopup::TerminalFont | DialogSelectPopup::UiFont => {
                    let ui_font = self.kind == DialogSelectPopup::UiFont;
                    let selected = if ui_font {
                        wb.preferences_draft.ui_font.clone()
                    } else {
                        wb.preferences_draft.terminal_font.clone()
                    }
                    .filter(|name| !name.trim().is_empty());
                    let mut choices = vec![(None, i18n("Default").to_owned())];
                    choices.extend(
                        dlg.font_picker_fonts
                            .iter()
                            .cloned()
                            .map(|name| (Some(name.clone()), name)),
                    );
                    choices
                        .into_iter()
                        .enumerate()
                        .map(|(i, (value, label))| {
                            let is_selected = selected == value;
                            create_select_option(("native-font-option", i), &ui, is_selected)
                                .on_click(dcx.listener(move |dlg, _, _, dcx| {
                                    dlg.workbench.update(dcx, |wb, wcx| {
                                        if ui_font {
                                            wb.preferences_draft.ui_font = value.clone();
                                        } else {
                                            wb.preferences_draft.terminal_font = value.clone();
                                        }
                                        wb.font_select_open = false;
                                        wb.ui_font_select_open = false;
                                        wcx.notify();
                                    });
                                    dcx.notify();
                                    dcx.stop_propagation();
                                }))
                                .child(create_select_value(label))
                                .into_any_element()
                        })
                        .collect()
                }
                DialogSelectPopup::AuthMethod | DialogSelectPopup::ProxyKind => {
                    dlg.render_auth_proxy_options(self.kind, &ui, dcx)
                }
                DialogSelectPopup::JumpProfile => {
                    let profiles = wb.ssh_explorer_profiles(dcx);
                    let highlighted = dlg.jump_profile_highlight;
                    profiles
                        .into_iter()
                        .enumerate()
                        .map(|(i, profile)| {
                            let label = format!(
                                "{} · {}@{}:{}",
                                profile.name,
                                profile.username,
                                profile.host,
                                if profile.port == 0 { 22 } else { profile.port },
                            );
                            let added = wb.jump_profile_added(&profile);
                            create_select_option(
                                ("native-jump-profile-option", i),
                                &ui,
                                i == highlighted,
                            )
                            .on_click(dcx.listener(move |dlg, _, _, dcx| {
                                let profile = profile.clone();
                                // Multi-select: each click toggles this profile and the
                                // menu stays open so several hops can be added at once.
                                dlg.workbench.update(dcx, |wb, wcx| {
                                    let result = wb.toggle_jump_host_from_profile(&profile);
                                    wb.status_message = result.err().unwrap_or_default();
                                    wcx.notify();
                                });
                                dcx.notify();
                                dcx.stop_propagation();
                            }))
                            .child(create_select_value(label))
                            .when(added, |el| {
                                el.child(create_select_indicator(
                                    IconName::Check,
                                    14.0,
                                    to_hsla(ui.ink),
                                ))
                            })
                            .into_any_element()
                        })
                        .collect()
                }
                DialogSelectPopup::JumpAuth => {
                    let selected = wb.draft_state.jump_auth;
                    let highlighted = dlg.jump_auth_highlight;
                    SshAuthPreference::ALL
                        .into_iter()
                        .enumerate()
                        .map(|(i, choice)| {
                            create_select_option(
                                ("native-jump-auth-option", i),
                                &ui,
                                choice == selected || i == highlighted,
                            )
                            .on_click(dcx.listener(move |dlg, _, _, dcx| {
                                dlg.jump_auth_select_open = false;
                                dlg.workbench.update(dcx, |wb, wcx| {
                                    wb.draft_state.jump_auth = choice;
                                    if choice != SshAuthPreference::Password {
                                        wb.draft_state.jump_password.zeroize();
                                        wb.draft_state.jump_remember_password = false;
                                    }
                                    if !matches!(
                                        choice,
                                        SshAuthPreference::Auto | SshAuthPreference::PrivateKey
                                    ) {
                                        wb.draft_state.jump_identity_file.clear();
                                    }
                                    wcx.notify();
                                });
                                dcx.notify();
                                dcx.stop_propagation();
                            }))
                            .child(create_select_value(i18n(choice.label())))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(term_ui::ui_text_size(11.0))
                                    .text_color(to_hsla(ui.muted))
                                    .child(i18n(choice.detail())),
                            )
                            .when(choice == selected, |el| el.child("✓"))
                            .into_any_element()
                        })
                        .collect()
                }
            };
            (ui, rows)
        });
        let height = px(create_select_menu_height_at_scale(
            rows.len(),
            window.scale_factor(),
        ));
        if self.kind == DialogSelectPopup::Folder && height != self.last_natural_height {
            // Reopen against the anchor so a menu opening upwards stays attached
            // when a branch changes the natural height (resize alone keeps its top fixed).
            let parent_window = dialog
                .read(cx)
                .workbench
                .read(cx)
                .dialog_state
                .dialog_window;
            window.remove_window();
            if let Some((_, handle)) = parent_window {
                cx.defer(move |app| {
                    let _ = handle.update(app, |dlg, window, dcx| {
                        if dlg.session_popup == Some(SessionPopup::Folder) {
                            dlg.show_folder_popup(window, dcx);
                        }
                    });
                });
            }
            return div().into_any_element();
        }
        let overflow = height > window.viewport_size().height + px(0.5);
        create_select_menu("folder-picker-popup", &ui)
            .size_full()
            .font_family(Workbench::ui_font_family(window))
            .child(create_select_scroll_area(
                "dialog-select-list",
                rows,
                &self.select_scroll,
                &ui,
                overflow,
            ))
            .into_any_element()
    }
}
