use super::*;

impl Workbench {
    pub(in crate::shell) fn render_center_terminal_panel(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex_1()
            .h_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(self.render_terminal_viewport_body(cx))
    }

    pub(in crate::shell) fn render_terminal_pane(
        &self,
        pane_active_idx: usize,
        pane_tabs: &[String],
        path: usize,
        area: Option<usize>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;
        let accent = self.active_accent();
        let active_tab = self.tabs.get(pane_active_idx);
        let folder_chain = active_tab
            .map(|t| self.explorer.folder_chain(t.profile.folder_id.as_deref()))
            .unwrap_or_default();
        let active_name = active_tab
            .map(|t| t.title.clone())
            .unwrap_or_else(|| "bash".to_owned());
        let is_favorite = active_tab.is_some_and(|t| t.profile.favorite);
        let bounds_map = self.terminal_split_bounds.clone();
        let pane_menu_bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let pane_menu_probe = pane_menu_bounds.clone();
        let pane_menu_target = active_tab.map(|tab| tab.id.clone());
        let pane_drop_target = pane_tabs.last().cloned();
        let drag_workspace = self.current_window;
        let drag_over_bg = to_hsla(ui.active);
        let drag_over_line = to_hsla(ui.control_focus);
        let (tab_scroll, last_active) = {
            let mut scrolls = self.pane_tab_scroll.borrow_mut();
            let entry = scrolls
                .entry((self.current_window, path))
                .or_insert_with(|| (ScrollHandle::new(), String::new()));
            let changed = active_tab.is_some_and(|tab| entry.1 != tab.id);
            if let Some(tab) = active_tab {
                entry.1 = tab.id.clone();
            }
            (entry.0.clone(), changed)
        };
        if last_active {
            if let Some(index) = pane_tabs
                .iter()
                .position(|id| Some(id) == active_tab.map(|active| &active.id))
            {
                tab_scroll.scroll_to_item(index);
            }
        }
        let tab_scroll_wheel = tab_scroll.clone();
        div()
            .id(("terminal-pane", path))
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(to_hsla(ui.terminal))
            .flex()
            .flex_col()
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_map.borrow_mut().insert(path, bounds);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(
                // Each pane owns its tab strip and activates on chrome clicks.
                div()
                    .id(("pane-tab-bar", path))
                    .drag_over::<TerminalTabDrag>(move |style, drag, _, _| {
                        if drag.workspace == drag_workspace { style.bg(drag_over_bg) } else { style }
                    })
                    .on_drop(cx.listener(move |this, drag: &TerminalTabDrag, window, cx| {
                        cx.stop_propagation();
                        if let Some(target) = &pane_drop_target { this.drop_terminal_tab(drag, target, false, window, cx); }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.activate_terminal_tab(pane_active_idx);
                            if let Some(tab) = this.tabs.get(pane_active_idx) {
                                let fh = tab.primary_view.read(cx).focus_handle.clone();
                                window.focus(&fh, cx);
                            }
                            cx.notify();
                        }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.active_tab_idx == pane_active_idx {
                            if let Some(tab) = this.tabs.get(pane_active_idx) {
                                let fh = tab.primary_view.read(cx).focus_handle.clone();
                                window.focus(&fh, cx);
                            }
                        }
                    }))
                    .h(px(m.tab_bar_height))
                    .w_full()
                    .bg(to_hsla(ui.tab_bar_bg))
                    .border_b_1()
                    .border_color(to_hsla(ui.line))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id(("pane-tab-scroll", path))
                            .min_w(px(0.0))
                            .overflow_x_scroll()
                            .track_scroll(&tab_scroll)
                            .on_scroll(cx.listener(move |_, ev: &ScrollEvent, _, cx| {
                                let dy = match ev.delta {
                                    ScrollDelta::Lines(pt) => pt.y * 32.0,
                                    ScrollDelta::Pixels(pt) => pt.y / px(1.0),
                                };
                                if dy.abs() > 0.1 {
                                    let cur = tab_scroll_wheel.offset();
                                    let max_x = tab_scroll_wheel.max_offset().x / px(1.0);
                                    tab_scroll_wheel.set_offset(point(px(((cur.x / px(1.0)) + dy).clamp(-max_x, 0.0)), cur.y));
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }))
                            .flex()
                            .items_center()
                            .h_full()
                            .children(
                                pane_tabs
                                    .iter()
                                    .filter_map(|id| self.tabs.iter().enumerate().find(|(_, tab)| &tab.id == id))
                                    .map(|(idx, tab)| {
                                        let active = idx == pane_active_idx;
                                        // Only the globally focused pane's selected tab keeps the
                                        // full active treatment (bright ink + gold sweep); other
                                        // panes keep their selected background but read as normal.
                                        let focused_pane = pane_active_idx == self.active_tab_idx;
                                        let full_active = active && focused_pane;
                                        let title = tab.title.clone();
                                        let close_id = tab.id.clone();
                                        let context_id = tab.id.clone();
                                        let icon_kind = match tab.profile.transport {
                                            TransportKind::Local => IconName::Terminal,
                                            TransportKind::Ssh
                                            | TransportKind::Telnet
                                            | TransportKind::RawTcp => IconName::Server,
                                            TransportKind::Serial => IconName::Serial,
                                        };
                                        let drop_id = tab.id.clone();
                                        let drop_highlight_id = drop_id.clone();
                                        let drag = TerminalTabDrag {
                                            id: tab.id.clone(), workspace: self.current_window,
                                            label: title.clone(), icon: icon_kind, ui: *ui,
                                            cursor_offset: point(px(0.0), px(0.0)),
                                        };
                                        div()
                                            .id(("term-tab", idx))
                                            .drag_over::<TerminalTabDrag>(move |style, drag, _, _| {
                                                if drag.workspace == drag_workspace && drag.id != drop_highlight_id { style.border_b_2().border_color(drag_over_line) } else { style }
                                            })
                                            .on_drag(drag, |info: &TerminalTabDrag, offset, _, cx| {
                                                let mut preview = info.clone(); preview.cursor_offset = offset; cx.new(|_| preview)
                                            })
                                            .on_drop(cx.listener(move |this, drag: &TerminalTabDrag, window, cx| {
                                                cx.stop_propagation(); this.drop_terminal_tab(drag, &drop_id, true, window, cx);
                                            }))
                                            .min_w(px(160.0))
                                            .max_w(px(160.0))
                                            .flex_shrink_0()
                                            .h_full()
                                            .bg(if active {
                                                to_hsla(ui.session_tab_active_bg)
                                            } else {
                                                to_hsla(ui.tab_bar_bg)
                                            })
                                            .relative()
                                            .child(
                                                div()
                                                    .absolute()
                                                    .top_0()
                                                    .bottom_0()
                                                    .right_0()
                                                    .w(px(1.0))
                                                    .bg(to_hsla(ui.line)),
                                            )
                                            .when_some(ui.session_tab_top_accent, |el, top_col| {
                                                el.when(full_active, |e| {
                                                    // Gold-theme accent: a soft glow sweeps slowly
                                                    // across the 2px top border. The bar animates
                                                    // its sprite in the scene, so GPUI does not
                                                    // re-render the window or terminal grid.
                                                    e.child(
                                                        metroterm_ui::light_sweep_bar(
                                                            std::time::Duration::from_millis(4500),
                                                            to_hsla(top_col),
                                                            96.0,
                                                            300.0,
                                                        )
                                                        .absolute()
                                                        .top_0()
                                                        .left_0()
                                                        .right_0()
                                                        .h(px(2.0)),
                                                    )
                                                })
                                            })
                                            .hover(|s| s.bg(to_hsla(ui.session_tab_hover_bg)))
                                            .flex()
                                            .items_center()
                                            .px(px(7.0))
                                            .gap(px(5.0))
                                            .cursor_pointer()
                                            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                                cx.stop_propagation();
                                                dismiss_metro_tooltips(cx);
                                                this.close_popovers();
                                                if let Some(target_idx) = this.tabs.iter().position(|tab| tab.id == context_id) {
                                                    this.activate_terminal_tab(target_idx);
                                                    this.terminal_context_target = Some(context_id.clone());
                                                    this.terminal_context_pos = (ev.position.x / px(1.0), ev.position.y / px(1.0));
                                                    this.active_popover = Some(FloatingPopover::TerminalTabContext);
                                                    this.bump_menu_anim();
                                                    this.show_workbench_popup(FloatingPopover::TerminalTabContext, window, cx);
                                                    this.active_input = ActiveTextInput::None;
                                                    window.focus(&this.focus_handle, cx);
                                                    cx.notify();
                                                }
                                            }))
                                            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                                                cx.stop_propagation();
                                                this.activate_terminal_tab(idx);
                                                if matches!(ev, gpui::ClickEvent::Mouse(click) if click.down.click_count >= 2) {
                                                    this.ask_window_dialog(WindowDialog::RenameTab(idx), window, cx);
                                                    return;
                                                }
                                                this.active_input = ActiveTextInput::None;
                                                if let Some(t) = this.tabs.get(idx) {
                                                    let fh = t
                                                        .primary_view
                                                        .read(cx)
                                                        .focus_handle
                                                        .clone();
                                                    window.focus(&fh, cx);
                                                }
                                                cx.notify();
                                            }))
                                            .child(create_icon(
                                                icon_kind,
                                                14.5,
                                                to_hsla(ui.icon_terminal_tab),
                                            ))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .whitespace_nowrap()
                                                    .text_size(metroterm_ui::ui_text_size(12.0))
                                                    .text_color(if full_active {
                                                        to_hsla(ui.ink)
                                                    } else {
                                                        to_hsla(ui.session_tab_ink)
                                                    })
                                                    .child(title),
                                            )
                                            .child(
                                                div()
                                                    .w(px(6.0))
                                                    .h(px(6.0))
                                                    .rounded(px(3.0))
                                                    .bg(to_hsla(if tab.primary_view.read(cx).session.is_alive() { ui.accent_online } else { ui.muted })),
                                            )
                                            .child(with_metro_tooltip(
                                                div()
                                                    .id(("term-tab-close", idx))
                                                    .w(px(18.0))
                                                    .h(px(18.0))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .hover(|s| s.bg(to_hsla(ui.hover)))
                                                    .active(|s| s.bg(to_hsla(ui.active)))
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    })
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            cx.stop_propagation();
                                                            this.request_close_tabs(vec![close_id.clone()], window, cx);
                                                        },
                                                    ))
                                                    .child(create_icon(
                                                        IconName::Close,
                                                        12.5,
                                                        to_hsla(ui.muted),
                                                    )),
                                                tr("Close terminal tab (Ctrl+Shift+W)"),
                                                ui,
                                            ))
                                    }),
                            ),
                    )
            )
            .when(self.layout.terminal_toolbar_visible, |el| el.child(
                // Each pane has its own terminal toolbar.
                div()
                    .id(("pane-toolbar", path))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.activate_terminal_tab(pane_active_idx);
                            if let Some(tab) = this.tabs.get(pane_active_idx) {
                                let fh = tab.primary_view.read(cx).focus_handle.clone();
                                window.focus(&fh, cx);
                            }
                            cx.notify();
                        }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.active_tab_idx == pane_active_idx {
                            if let Some(tab) = this.tabs.get(pane_active_idx) {
                                let fh = tab.primary_view.read(cx).focus_handle.clone();
                                window.focus(&fh, cx);
                            }
                        }
                    }))
                    .h(px(m.terminal_toolbar_height))
                    .w_full()
                    .bg(to_hsla(ui.terminal_toolbar_bg))
                    .border_b_1()
                    .border_color(to_hsla(ui.line))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        // Left 4 toolbar icons with divider
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(
                                create_icon_button(
                                    "tb-fullscreen",
                                    if self.layout.terminal_fullscreen {
                                        IconName::FullscreenExit
                                    } else {
                                        IconName::Fullscreen
                                    },
                                    16.0,
                                    28.0,
                                    28.0,
                                    if self.layout.terminal_fullscreen {
                                        to_hsla(accent)
                                    } else {
                                        to_hsla(ui.muted)
                                    },
                                    to_hsla(ui.hover),
                                    tr(if self.layout.terminal_fullscreen { "Exit terminal full screen" } else { "Maximize terminal panel" }),
                                    ui,
                                )
                                .when(self.layout.terminal_fullscreen, |el| {
                                    el.bg(to_hsla(ui.active))
                                })
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.layout.terminal_fullscreen =
                                            !this.layout.terminal_fullscreen;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                create_icon_button(
                                    "tb-find",
                                    IconName::Search,
                                    16.0,
                                    28.0,
                                    28.0,
                                    to_hsla(ui.muted),
                                    to_hsla(ui.hover),
                                    tr("Find in terminal (Ctrl+Shift+F)"),
                                    ui,
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.activate_terminal_tab(pane_active_idx);
                                        if let Some(tab) = this.tabs.get(this.active_tab_idx) {
                                            tab.primary_view.update(cx, |v, vcx| {
                                                v.toggle_find(vcx);
                                                if v.find_open {
                                                    window.focus(&v.focus_handle, vcx);
                                                }
                                            });
                                        }
                                    },
                                )),
                            )
                            .child(
                                div()
                                    .mx(px(3.0))
                                    .w(px(1.0))
                                    .h(px(15.0))
                                    .bg(to_hsla(ui.line)),
                            )
                            .child(
                                create_icon_button(
                                    "tb-clone",
                                    IconName::Copy,
                                    16.0,
                                    28.0,
                                    28.0,
                                    to_hsla(ui.muted),
                                    to_hsla(ui.hover),
                                    tr("Clone terminal session"),
                                    ui,
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.activate_terminal_tab(pane_active_idx);
                                        if let Some(profile) = this
                                            .tabs
                                            .get(this.active_tab_idx)
                                            .map(|t| t.profile.clone())
                                        {
                                            this.spawn_tab_from_profile(profile, cx);
                                            if let Some(tab) = this.tabs.get(this.active_tab_idx) {
                                                let fh =
                                                    tab.primary_view.read(cx).focus_handle.clone();
                                                window.focus(&fh, cx);
                                            }
                                        }
                                    },
                                )),
                            )
                            .child(
                                create_icon_button(
                                    "tb-reconnect",
                                    IconName::Refresh,
                                    16.0,
                                    28.0,
                                    28.0,
                                    to_hsla(ui.muted),
                                    to_hsla(ui.hover),
                                    tr("Reconnect"),
                                    ui,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.activate_terminal_tab(pane_active_idx);
                                        this.reconnect_active_tab(cx);
                                    },
                                )),
                            ),
                    )
                    .child(
                        // Center flex-1 Breadcrumb box: `Shell sessions › Local › bash ●`
                        div()
                            .flex_1()
                            .h(px(26.0))
                            .px(px(10.0))
                            .bg(to_hsla(ui.terminal_breadcrumb_bg))
                            .border_1()
                            .border_color(to_hsla(ui.terminal_breadcrumb_line))
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .children(folder_chain.into_iter().map(|seg| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_size(metroterm_ui::ui_text_size(11.5))
                                            .text_color(to_hsla(ui.muted))
                                            .child(seg),
                                    )
                                    .child(create_icon(
                                        IconName::ChevronRight,
                                        12.5,
                                        to_hsla(ui.muted),
                                    ))
                            }))
                            .child(
                                div()
                                    .text_size(metroterm_ui::ui_text_size(12.0))
                                    .text_color(to_hsla(ui.terminal_breadcrumb_ink))
                                    .child(active_name),
                            )
                            .child(
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded(px(3.0))
                                    .bg(to_hsla(if active_tab.is_some_and(|tab| tab.primary_view.read(cx).session.is_alive()) { ui.accent_online } else { ui.muted })),
                            ),
                    )
                    .child(
                        // Right toolbar: [Area] [Star] [Kebab]
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .when_some(area, |el, area| {
                                // Split panes are lettered A/B/C… in layout
                                // order; the focused pane's letter uses the
                                // accent while the others stay muted.
                                let focused = pane_active_idx == self.active_tab_idx;
                                el.child(
                                    div()
                                        .w(px(28.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(metroterm_ui::ui_text_size(11.5))
                                        .text_color(to_hsla(if focused {
                                            ui.accent_online
                                        } else {
                                            ui.muted
                                        }))
                                        .child(split_area_label(area)),
                                )
                            })
                            .child(
                                create_icon_button(
                                    "tb-star",
                                    if is_favorite {
                                        IconName::StarFilled
                                    } else {
                                        IconName::Star
                                    },
                                    16.0,
                                    28.0,
                                    28.0,
                                    if is_favorite {
                                        to_hsla(if self.theme.mode == MetroThemeMode::Light { ColorRgba::rgb(0xb7791f) } else { ColorRgba::rgb(0xf4bf75) })
                                    } else {
                                        to_hsla(ui.muted)
                                    },
                                    to_hsla(ui.hover),
                                    tr(if is_favorite { "Remove this session from favorites" } else { "Add this session to favorites" }),
                                    ui,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.activate_terminal_tab(pane_active_idx);
                                        this.toggle_active_favorite(cx);
                                    },
                                )),
                            )
                            .child(
                                create_icon_button(
                                    "tb-pane-menu",
                                    IconName::Kebab,
                                    16.5,
                                    28.0,
                                    28.0,
                                    if self.active_popover == Some(FloatingPopover::TerminalMore)
                                        && self.terminal_more_target == pane_menu_target
                                    {
                                        to_hsla(accent)
                                    } else {
                                        to_hsla(ui.muted)
                                    },
                                    to_hsla(ui.hover),
                                    tr("Pane menu"),
                                    ui,
                                )
                                .when(
                                    self.active_popover == Some(FloatingPopover::TerminalMore)
                                        && self.terminal_more_target == pane_menu_target,
                                    |el| el.bg(to_hsla(ui.active)),
                                )
                                .relative()
                                .child(canvas(move |bounds, _, _| pane_menu_probe.set(Some(bounds)), |_, (), _, _| {}).absolute().top_0().left_0().size_full())
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        if let Some(id) = pane_menu_target.clone() {
                                            if let Some(idx) = this.tabs.iter().position(|tab| tab.id == id) {
                                                this.activate_terminal_tab(idx);
                                                this.terminal_more_target = Some(id);
                                                this.terminal_more_anchor = pane_menu_bounds.get();
                                                this.toggle_popover(FloatingPopover::TerminalMore);
                                                this.show_workbench_popup(FloatingPopover::TerminalMore, window, cx);
                                                cx.notify();
                                            }
                                        }
                                    },
                                )),
                            ),
                    ),
            ))
            .when_some(active_tab.map(|t| t.primary_view.clone()), |el, view| {
                el.child(div().flex_1().w_full().overflow_hidden().child(view))
            })
    }

    pub(in crate::shell) fn render_terminal_viewport_body(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tree = if self.split_zoomed {
            self.tabs
                .get(self.active_tab_idx)
                .and_then(|t| {
                    self.terminal_split
                        .as_ref()
                        .and_then(|tree| tree.leaf_for(&t.id))
                })
                .cloned()
        } else {
            self.terminal_split.clone()
        };
        // Area letters (A/B/C…) appear only while the pane area is split;
        // a lone pane (or zoomed single pane) keeps the plain toolbar.
        let show_areas = tree.as_ref().is_some_and(|t| t.leaf_count() > 1);
        let mut area_index = 0usize;
        div()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .when_some(tree.clone(), |el, tree| {
                el.child(self.render_terminal_split(&tree, 1, show_areas, &mut area_index, cx))
            })
            .when(tree.is_none(), |el| {
                el.flex().items_center().justify_center().child(
                    create_dialog_secondary_button("terminal-empty-new", &self.theme.ui)
                        .child(tr("New local terminal tab"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.spawn_tab_from_profile(ConnectionProfile::local_default(), cx);
                            if let Some(tab) = this.tabs.get(this.active_tab_idx) {
                                let fh = tab.primary_view.read(cx).focus_handle.clone();
                                window.focus(&fh, cx);
                            }
                        })),
                )
            })
    }

    pub(in crate::shell) fn render_terminal_split(
        &self,
        node: &TerminalSplit,
        path: usize,
        show_areas: bool,
        area_index: &mut usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            TerminalSplit::Leaf { tab, tabs } => {
                // Assign the area slot before the tab lookup so a pane that is
                // mid-close does not shift the letters of the other panes.
                let area = if show_areas {
                    let index = *area_index;
                    *area_index += 1;
                    Some(index)
                } else {
                    None
                };
                let Some(idx) = self.tabs.iter().position(|t| &t.id == tab) else {
                    return div().into_any_element();
                };
                self.render_terminal_pane(idx, tabs, path, area, cx)
                    .into_any_element()
            }
            TerminalSplit::Branch {
                vertical,
                ratio,
                first,
                second,
            } => {
                let vertical = *vertical;
                let ratio = ratio.clamp(0.12, 0.88);
                let bounds_map = self.terminal_split_bounds.clone();
                let start_map = bounds_map.clone();
                let mut outer = div().relative().size_full().overflow_hidden().flex();
                if vertical {
                    outer = outer.flex_col();
                }
                let mut a = div().overflow_hidden().flex_shrink_0();
                let mut b = div().overflow_hidden().flex_shrink_0();
                if vertical {
                    a = a.w_full().h(relative(ratio));
                    b = b.w_full().h(relative(1.0 - ratio));
                } else {
                    a = a.h_full().w(relative(ratio));
                    b = b.h_full().w(relative(1.0 - ratio));
                }
                let mut handle = div()
                    .id(("terminal-splitter", path))
                    .absolute()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            if let Some(bounds) = start_map.borrow().get(&path).copied() {
                                let span = if vertical {
                                    bounds.size.height / px(1.0)
                                } else {
                                    bounds.size.width / px(1.0)
                                };
                                let start_pos = if vertical {
                                    ev.position.y / px(1.0)
                                } else {
                                    ev.position.x / px(1.0)
                                };
                                if span > 1.0 {
                                    this.drag_target = Some(DragTarget::TerminalSplitResize {
                                        path,
                                        vertical,
                                        start_pos,
                                        span,
                                        ratio,
                                    });
                                }
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }),
                    );
                if vertical {
                    handle = handle
                        .left_0()
                        .w_full()
                        .top(relative(ratio))
                        .mt(px(-2.0))
                        .h(px(5.0))
                        .cursor_ns_resize()
                        .child(
                            // Keep the hairline on the upper pane's last pixel.
                            // At the boundary it would paint over the lower
                            // pane's 2px top accent bar and make it look 1px.
                            div()
                                .absolute()
                                .left_0()
                                .w_full()
                                .top(px(1.0))
                                .h(px(1.0))
                                .bg(to_hsla(self.theme.ui.line)),
                        );
                } else {
                    handle = handle
                        .top_0()
                        .h_full()
                        .left(relative(ratio))
                        .ml(px(-2.0))
                        .w(px(5.0))
                        .cursor_ew_resize()
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .h_full()
                                .left(px(2.0))
                                .w(px(1.0))
                                .bg(to_hsla(self.theme.ui.line)),
                        );
                }
                outer
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                bounds_map.borrow_mut().insert(path, bounds);
                            },
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
                    .child(a.child(self.render_terminal_split(
                        first,
                        path * 2,
                        show_areas,
                        area_index,
                        cx,
                    )))
                    .child(b.child(self.render_terminal_split(
                        second,
                        path * 2 + 1,
                        show_areas,
                        area_index,
                        cx,
                    )))
                    .child(handle)
                    .into_any_element()
            }
        }
    }
}
