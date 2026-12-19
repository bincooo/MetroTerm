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
            if wb.active_popover == Some(kind) && wb.menu_anim_seq == generation {
                action(wb, window, cx);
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
    metroterm_ui::create_menu_panel(id, ui)
        .size_full()
        .font_family(Workbench::ui_font_family(window))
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
        let primary = ui.menu_shadow;
        let contact = ui.menu_shadow.with_alpha((ui.menu_shadow.a / 2).max(16));
        vec![
            BoxShadow {
                color: to_hsla(primary),
                offset: point(px(0.0), px(6.0)),
                blur_radius: px(18.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: to_hsla(contact),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(6.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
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
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        (matches!(self.window_dialog, Some(WindowDialog::Exit)) && !self.native_confirmation_open)
            .then(|| {
                self.render_window_dialog(WindowDialog::Exit, cx)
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
                    .text_size(metroterm_ui::ui_text_size(12.0))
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
                            tr("Minimize"),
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
                            tr(if is_maximized { "Restore" } else { "Maximize" }),
                            ui,
                        )
                        .on_click(|_, window, _| window.zoom_window()),
                    )
                    .child(with_metro_tooltip(
                        create_window_close_button("win-close", 38.0, ui, light_theme).on_click(
                            cx.listener(|this, _, window, cx| this.request_exit(window, cx)),
                        ),
                        tr("Close window"),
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

impl Render for NativeTopMenuWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let inset = metroterm_ui::METRO_COMPACT_SHADOW_INSET;
        set_shadow_input_region(window, inset, inset, inset, inset);
        let Some(wb) = self.workbench.upgrade() else {
            window.remove_window();
            return div().into_any_element();
        };
        let state = wb.read(cx);
        if state.open_menu != Some(self.menu)
            || state.menu_anim_seq != self.generation
            || self.submenu.is_some_and(|(id, generation)| {
                state.open_submenu.map(|v| v.0) != Some(id)
                    || state.native_submenu_generation != generation
            })
        {
            window.remove_window();
            return div().into_any_element();
        }
        wb.update(cx, |wb, wcx| {
            let ui = &wb.theme.ui;
            let rows = self.submenu.map_or_else(
                || wb.build_top_menu_rows(self.menu),
                |(id, _)| wb.build_submenu_rows(id),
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
                metroterm_ui::create_menu_scroll_content("native-top-menu-scroll")
                    .children(elements),
            );
            if self.submenu.is_some() {
                div()
                    .size_full()
                    // Start the transparent surface at the parent row's right edge:
                    // the left inset shows the fade without stealing the parent's input.
                    .p(px(metroterm_ui::METRO_COMPACT_SHADOW_INSET))
                    .child(panel.shadow(metroterm_ui::create_compact_menu_shadow(ui)))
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
                    .p(px(metroterm_ui::METRO_COMPACT_SHADOW_INSET))
                    .child(panel.shadow(metroterm_ui::create_compact_menu_shadow(ui)))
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
            || workbench.read(cx).menu_anim_seq != self.generation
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
                        "显示窗口",
                        0,
                        idx != wb.current_window,
                        Some(IconName::Layout),
                    ),
                    ("重命名窗口…", 1, true, Some(IconName::Rename)),
                    ("左移", 2, idx > 0, None),
                    ("右移", 3, idx + 1 < wb.windows.len(), None),
                    ("新建窗口", 4, true, Some(IconName::Plus)),
                    ("关闭窗口", 5, wb.windows.len() > 1, Some(IconName::Close)),
                ];
                native_menu_panel("native-window-menu", ui, window)
                    .children(rows.into_iter().map(|(label, action, enabled, icon)| {
                        let row = create_menu_row(
                            ("native-window-item", action as usize),
                            gpui::transparent_black(),
                        )
                        .gap(px(8.0))
                        .text_size(metroterm_ui::ui_text_size(11.5))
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
                        .child(div().flex_1().child(tr_legacy(label)))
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
                                .text_size(metroterm_ui::ui_text_size(12.0))
                                .text_color(to_hsla(ui.ink))
                                .child(tr(label)),
                        )
                        .child(
                            div()
                                .text_size(metroterm_ui::ui_text_size(11.0))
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
                                        wb.activate_terminal_tab(idx);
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
                let rows = wb.filer_more_menu_rows();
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
                        let row = Workbench::filer_menu_item(id, icon, label, hint, enabled, ui)
                            .when(enabled, |el| {
                                el.on_click(wcx.listener(move |_, _, _, cx| {
                                    cx.defer(defer_popover_action(
                                        parent_window,
                                        generation,
                                        FloatingPopover::FilerBlankContext,
                                        move |wb, window, cx| {
                                            wb.handle_filer_more_action(action, window, cx);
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
                let rows = wb.filer_more_menu_rows();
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
                        let row = Workbench::filer_menu_item(id, icon, label, hint, enabled, ui)
                            .when(enabled, |el| {
                                el.on_click(wcx.listener(move |_, _, _, cx| {
                                    cx.defer(defer_popover_action(
                                        parent_window,
                                        generation,
                                        FloatingPopover::FilerMore,
                                        move |wb, window, cx| {
                                            wb.handle_filer_more_action(action, window, cx);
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
                let Some(target) = wb.explorer_context_target.clone() else {
                    return div().into_any_element();
                };
                let ui = &wb.theme.ui;
                let favorite = if let ExplorerTarget::Profile(id) = &target {
                    wb.explorer
                        .profiles
                        .iter()
                        .find(|p| &p.id == id)
                        .is_some_and(|p| p.favorite)
                } else {
                    false
                };
                let items = explorer_context_rows(&target, favorite);
                native_menu_panel("native-explorer-context", ui, window)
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
                            .text_size(metroterm_ui::ui_text_size(11.5))
                            .text_color(to_hsla(ui.ink))
                            .child(create_icon(icon, 14.0, to_hsla(ui.muted)))
                            .child(tr_legacy(label))
                            .on_click(wcx.listener(move |_, _, _, cx| {
                                let target = target.clone();
                                cx.defer(defer_popover_action(
                                    parent_window,
                                    generation,
                                    FloatingPopover::ExplorerContext,
                                    move |wb, window, cx| {
                                        wb.handle_explorer_menu_action(target, action, window, cx);
                                    },
                                ));
                            }))
                            .into_any_element()
                        } else {
                            create_menu_separator(ui).into_any_element()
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
                        metroterm_ui::create_menu_scroll_content("native-terminal-text-scroll")
                            .children(
                                terminal_text_context_rows(selected, has_line)
                                    .into_iter()
                                    .map(|item| {
                                        let row = metroterm_ui::create_icon_menu_row(
                                            ("native-terminal-text-item", item.action),
                                            item.icon,
                                            tr(item.label),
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
                let ui = &wb.theme.ui;
                let rows = session_list_context_rows();
                native_menu_panel("native-session-list", ui, window)
                    .children(rows.into_iter().map(
                        |(action, icon, label, hint, separator_before)| {
                            let row = tab_menu_row(
                                ("native-session-item", action),
                                icon,
                                label,
                                hint,
                                true,
                                ui,
                            )
                            .on_click(wcx.listener(
                                move |_, _, _, cx| {
                                    cx.defer(defer_popover_action(
                                        parent_window,
                                        generation,
                                        FloatingPopover::SessionListContext,
                                        move |wb, window, cx| {
                                            wb.handle_terminal_tab_context_action(
                                                action, window, cx,
                                            );
                                        },
                                    ));
                                },
                            ));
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
                            .text_size(metroterm_ui::ui_text_size(11.5))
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
                                            wb.status_message = "已分割面板".into();
                                            wb.persist_workspaces();
                                        } else {
                                            wb.status_message = "面板空间不足，无法分割".into();
                                        }
                                        cx.notify();
                                    }))
                            })
                            .child(create_icon(
                                IconName::Layout,
                                14.0,
                                to_hsla(if can_split { ui.muted } else { ui.faint }),
                            ))
                            .child(tr("Split")),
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
                                    wb.select_dock_view(zone, pane_idx, view);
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
                let ui = &wb.theme.ui;
                native_menu_panel("native-monitor-process-menu", ui, window)
                    .children(monitor_context_rows().into_iter().enumerate().map(
                        |(i, (icon, label, hint, action))| {
                            div()
                                .flex()
                                .flex_col()
                                .when(i == 2, |el| el.child(create_menu_separator(ui)))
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
                                        action.permitted(wb.monitor_process_target.as_ref()),
                                        ui,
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
                let valid =
                    wb.filer_row_context
                        .as_ref()
                        .is_some_and(|(target, directory, lease)| {
                            wb.filer_row_context_is_valid(target, directory, lease.as_ref())
                        });
                if !valid {
                    wb.close_popovers();
                    wcx.notify();
                    return div().into_any_element();
                }
                let (target, _, _) = wb.filer_row_context.as_ref().expect("validated above");
                let ui = &wb.theme.ui;
                let rows = wb.filer_row_context_rows(target);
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
                            let row = filer_context_row(
                                ("native-filer-context-item", action),
                                icon,
                                tr(label),
                                hint,
                                enabled,
                                ui,
                            )
                            .when(enabled, |el| {
                                el.on_click(wcx.listener(move |_, _, _, cx| {
                                    cx.defer(defer_popover_action(
                                        parent_window,
                                        generation,
                                        FloatingPopover::FilerRowContext,
                                        move |wb, window, cx| {
                                            wb.handle_filer_row_context_action(action, window, cx);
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
                FloatingPopover::SenderTarget => SenderTargetMode::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(i, mode)| {
                        create_select_option(
                            ("native-sender-target", i),
                            &ui,
                            wb.sender.target_mode == mode,
                        )
                        .on_click(wcx.listener(move |wb, _, _, cx| {
                            wb.sender.target_mode = mode;
                            wb.close_popovers();
                            cx.notify();
                        }))
                        .child(create_select_value(tr(mode.label())))
                        .into_any_element()
                    })
                    .collect(),
                FloatingPopover::MonitorInterval => [1u64, 2, 5]
                    .into_iter()
                    .enumerate()
                    .map(|(i, secs)| {
                        create_select_option(
                            ("native-monitor-interval", i),
                            &ui,
                            wb.monitor_interval_secs == secs,
                        )
                        .on_click(wcx.listener(move |wb, _, _, cx| {
                            wb.set_monitor_interval(secs);
                            wb.close_popovers();
                            cx.notify();
                        }))
                        .child(create_select_value(if wb.language == Language::English {
                            format!("{secs} s")
                        } else {
                            format!("{secs} 秒")
                        }))
                        .into_any_element()
                    })
                    .collect(),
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
            let inset = metroterm_ui::METRO_COMPACT_SHADOW_INSET;
            set_shadow_input_region(window, inset, inset, inset, inset);
        }
        let ui = self.workbench.upgrade().and_then(|wb| {
            let state = wb.read(cx);
            (state.active_popover == Some(self.kind) && state.menu_anim_seq == self.generation)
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
                .p(px(metroterm_ui::METRO_COMPACT_SHADOW_INSET))
                .child(
                    div()
                        .size_full()
                        .shadow(metroterm_ui::create_compact_popup_shadow(&ui))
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
        if wb.native_confirmation_open || wb.layout.active_modal != Some(parent.modal) {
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
                    let selected = wb.draft_parent_folder.clone();
                    let rows = wb.explorer.folder_picker_rows(&dlg.folder_picker_folded);
                    rows.into_iter()
                        .map(|row| {
                            let is_selected = row.id == selected;
                            dlg.render_folder_picker_row(row, is_selected, &ui, dcx)
                                .into_any_element()
                        })
                        .collect()
                }
                DialogSelectPopup::Shell => {
                    let selected = wb.draft_session_host.clone();
                    let mut choices =
                        vec![(String::new(), tr("Default shell ($SHELL)").to_owned())];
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
                                        wb.draft_session_host = value;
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
                    let selected = wb.draft_session_term.clone();
                    let mut choices =
                        vec![(String::new(), tr("Default (xterm-256color)").to_owned())];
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
                                        wb.draft_session_term = value;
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
                            .child(create_select_value(tr(sound.label())))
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
                    let selected = wb.tunnels.draft.session_tab.clone().or_else(|| {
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
                                    wb.tunnels.draft.session_tab = Some(id.clone());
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
                                    .text_size(metroterm_ui::ui_text_size(10.0))
                                    .text_color(to_hsla(ui.muted))
                                    .child(tr("Invalid or missing")),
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
                                            .text_size(metroterm_ui::ui_text_size(10.0))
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
                    let mut choices = vec![(None, tr("Default").to_owned())];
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
                    let profiles = wb.ssh_explorer_profiles();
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
                                    let error = wb.toggle_jump_host_from_profile(&profile);
                                    wb.status_message = error;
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
                    let selected = wb.jump_auth;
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
                                    wb.jump_auth = choice;
                                    if choice != SshAuthPreference::Password {
                                        wb.jump_password.zeroize();
                                        wb.jump_remember_password = false;
                                    }
                                    if !matches!(
                                        choice,
                                        SshAuthPreference::Auto | SshAuthPreference::PrivateKey
                                    ) {
                                        wb.jump_identity_file.clear();
                                    }
                                    wcx.notify();
                                });
                                dcx.notify();
                                dcx.stop_propagation();
                            }))
                            .child(create_select_value(tr(choice.label())))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(metroterm_ui::ui_text_size(11.0))
                                    .text_color(to_hsla(ui.muted))
                                    .child(tr(choice.detail())),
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
            let parent_window = dialog.read(cx).workbench.read(cx).dialog_window;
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
