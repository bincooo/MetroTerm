use super::*;

impl Workbench {
    pub(in crate::shell) fn bump_menu_anim(&mut self) {
        self.menu_anim_seq = self.menu_anim_seq.wrapping_add(1);
    }

    pub(in crate::shell) fn set_open_menu(&mut self, next: Option<TopMenu>) {
        self.native_workbench_popup_open = false;
        if self.open_menu != next {
            self.open_menu = next;
            self.open_submenu = None;
            self.hovered_menu_code = None;
            self.bump_menu_anim();
        }
    }

    pub(in crate::shell) fn toggle_popover(&mut self, pop: FloatingPopover) {
        self.native_workbench_popup_open = false;
        self.open_menu = None;
        self.open_submenu = None;
        self.hovered_menu_code = None;
        if self.active_popover == Some(pop) {
            self.active_popover = None;
        } else {
            self.active_popover = Some(pop);
            self.bump_menu_anim();
        }
    }

    pub(in crate::shell) fn show_native_top_menu(
        &mut self,
        menu: TopMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = TopMenu::ALL.iter().position(|item| *item == menu) else {
            return;
        };
        let Some(anchor) = self.top_menu_bounds[index].get() else {
            return;
        };
        let Some(parent_window) = window.window_handle().downcast::<Workbench>() else {
            return;
        };
        let rows = self.build_top_menu_rows(menu);
        let width = px(self.menu_popup_width(&rows, window, 100_000.0));
        let height = px(top_menu_height_at_scale(&rows, window.scale_factor()).min(
            (window.viewport_size().height / px(1.0) - (anchor.bottom() / px(1.0)) - 32.0)
                .max(120.0),
        ));
        let inset = px(metroterm_ui::METRO_COMPACT_SHADOW_INSET);
        let origin = native_popup_origin(
            window.bounds().origin,
            anchor,
            metroterm_ui::METRO_COMPACT_SHADOW_INSET,
            false,
        );
        let surface_bounds = clamp_popup_to_work_area(
            window,
            cx,
            shadowed_popup_bounds_scaled(origin, size(width, height), window.scale_factor()),
        );
        let parent = window.window_handle();
        let generation = self.menu_anim_seq;
        let wb = cx.entity();
        cx.defer(move |app| {
            if wb.read(app).open_menu != Some(menu) || wb.read(app).menu_anim_seq != generation {
                return;
            }
            use gpui::popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions};
            let options = |kind| {
                workbench_popup_options(
                    surface_bounds,
                    kind,
                    WindowBackgroundAppearance::Transparent,
                )
            };
            let anchored = WindowKind::AnchoredPopup(PopupOptions {
                parent,
                anchor_rect: anchor,
                anchor: PopupAnchor::BottomLeft,
                gravity: PopupGravity::BottomRight,
                constraint_adjustment: PopupConstraintAdjustment::empty(),
                offset: point(-inset, px(0.0)),
                grab: false,
            });
            let open = |app: &mut App, opts| {
                let parent = wb.clone();
                app.open_window(opts, move |_, pcx| {
                    pcx.new(|cx| {
                        cx.observe(&parent, |_, _, cx| cx.notify()).detach();
                        NativeTopMenuWindow {
                            workbench: parent.downgrade(),
                            parent_window,
                            menu,
                            generation,
                            submenu: None,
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

    pub(in crate::shell) fn show_native_submenu(
        &mut self,
        sub: SubMenuId,
        anchor: Bounds<Pixels>,
        window: &mut Window,
        parent_window: WindowHandle<Workbench>,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.open_menu else {
            return;
        };
        let rows = self.build_submenu_rows(sub);
        let width = px(self.menu_popup_width(&rows, window, 100_000.0));
        let height = px(top_menu_height_at_scale(&rows, window.scale_factor()));
        let inset = px(metroterm_ui::METRO_COMPACT_SHADOW_INSET);
        let surface_bounds = clamp_popup_to_work_area(
            window,
            cx,
            submenu_shadowed_popup_bounds_scaled(
                window.bounds().origin,
                anchor,
                size(width, height),
                window.scale_factor(),
            ),
        );
        let popup_parent = window.window_handle();
        let generation = self.menu_anim_seq;
        let sub_generation = self.native_submenu_generation;
        let wb = cx.entity();
        cx.defer(move |app| {
            if wb.read(app).open_menu != Some(menu)
                || wb.read(app).menu_anim_seq != generation
                || wb.read(app).open_submenu.map(|v| v.0) != Some(sub)
                || wb.read(app).native_submenu_generation != sub_generation
            {
                return;
            }
            use gpui::popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions};
            let options = |kind| {
                workbench_popup_options(
                    surface_bounds,
                    kind,
                    WindowBackgroundAppearance::Transparent,
                )
            };
            let anchored = WindowKind::AnchoredPopup(PopupOptions {
                parent: popup_parent,
                anchor_rect: anchor,
                anchor: PopupAnchor::TopRight,
                gravity: PopupGravity::BottomRight,
                constraint_adjustment: PopupConstraintAdjustment::empty(),
                offset: point(px(0.0), px(-MENU_SUBMENU_RAISE) - inset),
                grab: false,
            });
            let open = |app: &mut App, opts| {
                let parent = wb.clone();
                app.open_window(opts, move |_, pcx| {
                    pcx.new(|cx| {
                        cx.observe(&parent, |_, _, cx| cx.notify()).detach();
                        NativeTopMenuWindow {
                            workbench: parent.downgrade(),
                            parent_window,
                            menu,
                            generation,
                            submenu: Some((sub, sub_generation)),
                        }
                    })
                })
            };
            let _ = open(app, options(anchored)).or_else(|_| open(app, options(WindowKind::PopUp)));
        });
    }
}

impl Workbench {
    pub(in crate::shell) fn top_menu_hover_color(mode: MetroThemeMode) -> ColorRgba {
        match mode {
            MetroThemeMode::Dark => ColorRgba::rgb(0x383838),
            MetroThemeMode::Light => ColorRgba::rgb(0xe3e3e3),
            MetroThemeMode::Gold => ColorRgba::rgb(0x4b3e2b),
        }
    }

    pub(in crate::shell) fn top_menu_widths(window: &Window) -> [f32; 6] {
        let family = Self::ui_font_family(window);
        TopMenu::ALL.map(|menu| {
            (menu_text_width(
                window,
                menu.display_label(),
                family.clone(),
                metroterm_ui::ui_text_size(11.5) / px(1.0),
            ) + 16.0)
                .ceil()
        })
    }

    pub(in crate::shell) fn menu_popup_width(
        &self,
        rows: &[TopMenuRow],
        window: &Window,
        win_w: f32,
    ) -> f32 {
        let family = Self::ui_font_family(window);
        let width = rows
            .iter()
            .filter_map(|row| {
                let TopMenuRow::Item {
                    code,
                    label,
                    shortcut,
                    submenu,
                    ..
                } = row
                else {
                    return None;
                };
                let visible = if (200..206).contains(code) || (1000..=1031).contains(code) {
                    label.as_str()
                } else {
                    tr_legacy(label)
                };
                let label_w = menu_text_width(
                    window,
                    visible,
                    family.clone(),
                    metroterm_ui::ui_text_size(12.0) / px(1.0),
                );
                let shortcut_w = if shortcut.is_empty() {
                    0.0
                } else {
                    12.0 + menu_text_width(
                        window,
                        shortcut,
                        self.mono_font_family.clone(),
                        metroterm_ui::ui_text_size(11.0) / px(1.0),
                    )
                };
                let arrow_w = if submenu.is_some() { 20.0 } else { 0.0 };
                // Border + horizontal padding + icon slot + label gap + trailing breathing room.
                Some(2.0 + 10.0 + 8.0 + 14.0 + 8.0 + label_w + shortcut_w + arrow_w + 4.0)
            })
            .fold(0.0, f32::max);
        let min_width = if rows
            .iter()
            .any(|r| matches!(r, TopMenuRow::Item { code: 17, .. }))
        {
            300.0
        } else {
            100.0
        };
        width.ceil().max(min_width).min((win_w - 8.0).max(1.0))
    }

    pub(in crate::shell) fn render_menu_bar(
        &self,
        widths: [f32; 6],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;
        let accent = self.active_accent();
        let focus_colors = focus_button_colors(ui, accent, self.layout.focus_mode);
        let menu_hover = to_hsla(ui.active);
        let is_search_open = self.layout.active_modal == Some(ActiveModal::CommandPalette);

        // Gold paints the bar with a static top-lit gradient; the other
        // themes keep the solid token so their flat chrome is unchanged.
        let menu_bar_fill = ui
            .menu_bar_gradient
            .map(|(top, bottom)| {
                linear_gradient(
                    180.0,
                    linear_color_stop(to_hsla(top), 0.0),
                    linear_color_stop(to_hsla(bottom), 1.0),
                )
            })
            .unwrap_or_else(|| to_hsla(ui.menu_bar_bg).into());
        div()
            .h(px(m.menu_bar_height))
            .w_full()
            .flex_shrink_0()
            .bg(menu_bar_fill)
            .border_b_1()
            .border_color(to_hsla(ui.menu_bar_line))
            .pl(px(MENU_BAR_LEFT))
            .pr(px(4.0))
            .flex()
            .items_stretch()
            .justify_between()
            .child(
                // Top menus open and switch only on click.
                div()
                    .h_full()
                    .flex()
                    .items_stretch()
                    .gap(px(MENU_BAR_GAP))
                    .children(TopMenu::ALL.into_iter().enumerate().map(|(idx, menu)| {
                        let is_open = self.open_menu == Some(menu);
                        let bounds_probe = self.top_menu_bounds[idx].clone();
                        with_metro_tooltip(
                            div()
                                .id(("menu-top", idx))
                                .relative()
                                .child(
                                    canvas(
                                        move |bounds, _, _| bounds_probe.set(Some(bounds)),
                                        |_, (), _, _| {},
                                    )
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size_full(),
                                )
                                .w(px(widths[idx]))
                                .flex_shrink_0()
                                .h_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(if is_open {
                                    menu_hover
                                } else {
                                    gpui::transparent_black()
                                })
                                .text_size(metroterm_ui::ui_text_size(11.5))
                                .font_weight(gpui::FontWeight::NORMAL)
                                .text_color(to_hsla(ui.menu_item_ink))
                                .hover(move |s| s.bg(menu_hover))
                                .active(|s| s.bg(to_hsla(ui.active)))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.active_popover = None;
                                    let next = if this.open_menu == Some(menu) {
                                        None
                                    } else {
                                        Some(menu)
                                    };
                                    this.set_open_menu(next);
                                    if next.is_some() {
                                        this.show_native_top_menu(menu, window, cx);
                                    }
                                    cx.notify();
                                }))
                                .child(menu.display_label()),
                            tr("{menu} menu").replace("{menu}", tr(menu.label_en())),
                            ui,
                        )
                    })),
            )
            .child(
                // Right Menu Tools (borderless, full row height on hover/focus/active): 🔍  ⛩ 隧道  ⛶ 专注模式
                div()
                    .h_full()
                    .flex()
                    .items_stretch()
                    .gap(px(2.0))
                    .child(with_metro_tooltip(
                        div()
                            .id("menu-tool-search")
                            .w(px(28.0))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(if is_search_open {
                                to_hsla(ui.active)
                            } else {
                                gpui::transparent_black()
                            })
                            .hover(|s| s.bg(to_hsla(ui.hover)))
                            .active(|s| s.bg(to_hsla(ui.active)))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_modal_window(ActiveModal::CommandPalette, cx);
                            }))
                            .child(create_icon(
                                IconName::Search,
                                14.0,
                                to_hsla(if is_search_open {
                                    ui.ink
                                } else {
                                    ui.menu_item_ink
                                }),
                            )),
                        tr("Command palette (Ctrl+Shift+P)"),
                        ui,
                    ))
                    .child(with_metro_tooltip(
                        div()
                            .id("menu-tool-tunnels")
                            .px(px(7.0))
                            .h_full()
                            .bg(gpui::transparent_black())
                            .hover(|s| s.bg(to_hsla(ui.hover)).text_color(to_hsla(ui.ink)))
                            .active(|s| s.bg(to_hsla(ui.active)))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(metroterm_ui::ui_text_size(11.5))
                            .text_color(to_hsla(ui.menu_item_ink))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_popovers();
                                if this.is_dock_view_visible(DockPanelView::Tunnels) {
                                    this.layout.right_panel_visible = false;
                                    this.status_message = "隧道 面板已关闭".to_owned();
                                } else {
                                    this.open_dock_view_in_zone(
                                        DockZone::Right,
                                        DockPanelView::Tunnels,
                                    );
                                    this.status_message = "已打开 SSH 隧道面板".to_owned();
                                }
                                cx.notify();
                            }))
                            .child(create_icon(
                                IconName::Tunnel,
                                14.0,
                                to_hsla(ui.menu_item_ink),
                            ))
                            .child(tr("Tunnels")),
                        tr("SSH forwarding tunnels"),
                        ui,
                    ))
                    .child(with_metro_tooltip(
                        div()
                            .id("menu-tool-focus")
                            .px(px(7.0))
                            .h_full()
                            .bg(to_hsla(focus_colors.base))
                            .hover(move |s| {
                                s.bg(to_hsla(focus_colors.hover))
                                    .text_color(to_hsla(focus_colors.hover_ink))
                            })
                            .active(move |s| s.bg(to_hsla(focus_colors.pressed)))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(metroterm_ui::ui_text_size(11.5))
                            .text_color(to_hsla(focus_colors.ink))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_popovers();
                                this.toggle_focus_mode(window, cx);
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_focus_settings(window, cx);
                                }),
                            )
                            .child(create_icon(
                                IconName::Focus,
                                14.0,
                                to_hsla(focus_colors.ink),
                            ))
                            .child(tr("Focus mode")),
                        tr(if self.layout.focus_mode {
                            "Exit focus mode (Ctrl+Shift+F)"
                        } else {
                            "Enter focus mode (Ctrl+Shift+F)"
                        }),
                        ui,
                    )),
            )
    }

    pub(in crate::shell) fn session_menu_rows(has_tab: bool) -> Vec<TopMenuRow> {
        let item = |code: u16,
                    icon: Option<IconName>,
                    label: &str,
                    shortcut: &'static str,
                    submenu: Option<SubMenuId>,
                    disabled: bool| {
            TopMenuRow::Item {
                code,
                icon,
                checked: false,
                label: label.to_owned(),
                shortcut,
                submenu,
                disabled,
            }
        };

        vec![
            item(
                1,
                Some(IconName::Plus),
                "New Session…",
                "Alt+N",
                None,
                false,
            ),
            item(
                2,
                Some(IconName::Copy),
                "Duplicate Session",
                "",
                None,
                !has_tab,
            ),
            TopMenuRow::Separator,
            item(
                3,
                Some(IconName::Unplug),
                "Disconnect Session",
                "",
                None,
                !has_tab,
            ),
            item(
                4,
                Some(IconName::Refresh),
                "Reconnect Session",
                "",
                None,
                !has_tab,
            ),
            TopMenuRow::Separator,
            item(
                5,
                Some(IconName::History),
                "Open Recent",
                "",
                Some(SubMenuId::Recent),
                false,
            ),
            TopMenuRow::Separator,
            item(
                17,
                Some(IconName::Save),
                "Save Session As…",
                "Ctrl+Shift+S",
                None,
                !has_tab,
            ),
            item(
                7,
                Some(IconName::Download),
                "Save Selection As…",
                "",
                None,
                !has_tab,
            ),
            TopMenuRow::Separator,
            item(8, Some(IconName::Proxy), "Proxy…", "", None, false),
            item(
                9,
                Some(IconName::Log),
                "Log",
                "",
                Some(SubMenuId::Log),
                false,
            ),
            item(
                10,
                None,
                "Preferences",
                "",
                Some(SubMenuId::Preferences),
                false,
            ),
            TopMenuRow::Separator,
            item(
                11,
                Some(IconName::Close),
                "Close View",
                "Ctrl+Shift+W",
                None,
                !has_tab,
            ),
            item(12, None, "Close All Views", "", None, !has_tab),
            TopMenuRow::Separator,
            item(13, None, "Exit", "Alt+F4", None, false),
        ]
    }

    pub(in crate::shell) fn resolve_sender_target_popup_rect(
        bx: f32,
        by: f32,
        bw: f32,
        bh: f32,
        menu_h: f32,
        win_h: f32,
    ) -> (f32, f32, f32, f32, bool) {
        create_select_popup_rect_fit(bx, by, bw, bh, menu_h, win_h)
    }

    pub(in crate::shell) fn build_top_menu_rows(&self, menu: TopMenu) -> Vec<TopMenuRow> {
        if menu == TopMenu::Window {
            return Self::window_menu_rows(&self.windows, self.current_window);
        }
        let mut rows = Self::top_menu_rows(menu, &self.layout, !self.tabs.is_empty());
        if menu == TopMenu::Session {
            let has_recent = self
                .recent_profile_ids
                .iter()
                .any(|id| self.explorer.profiles.iter().any(|p| &p.id == id));
            for row in &mut rows {
                if let TopMenuRow::Item {
                    code: 5, disabled, ..
                } = row
                {
                    *disabled = !has_recent;
                }
            }
        }
        rows
    }

    pub(in crate::shell) fn window_menu_rows(
        windows: &[WorkWindow],
        current: usize,
    ) -> Vec<TopMenuRow> {
        let item = |code, icon, label: &str, shortcut, disabled| TopMenuRow::Item {
            code,
            icon,
            checked: false,
            label: label.to_owned(),
            shortcut,
            submenu: None,
            disabled,
        };
        let multiple = windows.len() > 1;
        let mut rows = vec![
            item(
                300,
                Some(IconName::Plus),
                "New Window",
                "",
                windows.len() >= 32,
            ),
            item(301, Some(IconName::Rename), "Rename Window…", "", false),
            item(302, Some(IconName::Close), "Close Window", "", !multiple),
            TopMenuRow::Separator,
            item(303, None, "Previous Window", "Ctrl+Shift+PgUp", !multiple),
            item(304, None, "Next Window", "Ctrl+Shift+PgDn", !multiple),
            TopMenuRow::Separator,
        ];
        const SHORTCUTS: [&str; 9] = [
            "Ctrl+Shift+1",
            "Ctrl+Shift+2",
            "Ctrl+Shift+3",
            "Ctrl+Shift+4",
            "Ctrl+Shift+5",
            "Ctrl+Shift+6",
            "Ctrl+Shift+7",
            "Ctrl+Shift+8",
            "Ctrl+Shift+9",
        ];
        rows.extend(
            windows
                .iter()
                .take(32)
                .enumerate()
                .map(|(idx, window)| TopMenuRow::Item {
                    code: 1000 + idx as u16,
                    icon: None,
                    checked: idx == current,
                    label: window.name.clone(),
                    shortcut: SHORTCUTS.get(idx).copied().unwrap_or(""),
                    submenu: None,
                    disabled: false,
                }),
        );
        rows
    }

    pub(in crate::shell) fn top_menu_rows(
        menu: TopMenu,
        layout: &WorkbenchLayoutState,
        has_tab: bool,
    ) -> Vec<TopMenuRow> {
        use metroterm_workspace::{GutterMode, KeyRoutingMode};
        let item = |code: u16,
                    icon: Option<IconName>,
                    checked: bool,
                    label: &str,
                    shortcut: &'static str,
                    submenu: Option<SubMenuId>,
                    disabled: bool| {
            TopMenuRow::Item {
                code,
                icon,
                checked,
                label: label.to_owned(),
                shortcut,
                submenu,
                disabled,
            }
        };

        match menu {
            TopMenu::Session => Self::session_menu_rows(has_tab),
            TopMenu::View => {
                let show_time = matches!(
                    layout.gutter_mode,
                    GutterMode::DualTimeAndLine | GutterMode::Timestamps
                );
                let show_line = matches!(
                    layout.gutter_mode,
                    GutterMode::DualTimeAndLine | GutterMode::LineNumbers
                );
                vec![
                    item(20, None, false, "缩放", "", Some(SubMenuId::Zoom), !has_tab),
                    TopMenuRow::Separator,
                    item(21, None, show_time, "显示时间", "", None, false),
                    item(22, None, show_line, "显示行号", "Ctrl+Shift+G", None, false),
                    item(
                        28,
                        None,
                        layout.highlight_keywords,
                        "关键词高亮",
                        "",
                        None,
                        false,
                    ),
                    TopMenuRow::Separator,
                    item(
                        26,
                        Some(IconName::Focus),
                        layout.focus_mode,
                        "专注模式",
                        "Ctrl+Shift+F",
                        None,
                        false,
                    ),
                    item(29, None, false, "Focus mode settings…", "", None, false),
                    item(27, Some(IconName::Lock), false, "锁定屏幕", "", None, false),
                ]
            }
            TopMenu::Mode => vec![
                item(
                    30,
                    Some(if layout.terminal_fullscreen {
                        IconName::FullscreenExit
                    } else {
                        IconName::Fullscreen
                    }),
                    layout.terminal_fullscreen,
                    "全屏显示",
                    "F11",
                    None,
                    false,
                ),
                TopMenuRow::Separator,
                item(
                    31,
                    None,
                    layout.key_routing == KeyRoutingMode::Remote,
                    "远程模式",
                    "",
                    None,
                    false,
                ),
                item(
                    32,
                    None,
                    layout.key_routing == KeyRoutingMode::Local,
                    "本地模式",
                    "",
                    None,
                    false,
                ),
            ],
            TopMenu::Tools => vec![
                item(
                    40,
                    Some(IconName::Search),
                    false,
                    "命令面板...",
                    "Ctrl+Shift+P",
                    None,
                    false,
                ),
                item(
                    42,
                    Some(IconName::Terminal),
                    false,
                    "快捷命令片段...",
                    "",
                    None,
                    false,
                ),
                item(
                    41,
                    Some(IconName::Tunnel),
                    false,
                    "隧道...",
                    "",
                    None,
                    false,
                ),
            ],
            TopMenu::Window => Vec::new(),
            TopMenu::Help => vec![
                item(
                    60,
                    Some(IconName::Info),
                    false,
                    "关于 MetroTerm...",
                    "",
                    None,
                    false,
                ),
                TopMenuRow::Separator,
                item(
                    61,
                    None,
                    false,
                    &format!("MetroTerm {}", env!("CARGO_PKG_VERSION")),
                    "GPUI",
                    None,
                    true,
                ),
            ],
        }
    }

    pub(in crate::shell) fn build_submenu_rows(&self, sub: SubMenuId) -> Vec<TopMenuRow> {
        let item = |code: u16,
                    icon: Option<IconName>,
                    label: String,
                    shortcut: &'static str,
                    disabled: bool| {
            TopMenuRow::Item {
                code,
                icon,
                checked: false,
                label,
                shortcut,
                submenu: None,
                disabled,
            }
        };

        match sub {
            SubMenuId::Recent => {
                let mut rows = Vec::new();
                for (i, prof) in self
                    .recent_profile_ids
                    .iter()
                    .filter_map(|id| self.explorer.profiles.iter().find(|p| &p.id == id))
                    .take(6)
                    .enumerate()
                {
                    let ic = match prof.transport {
                        TransportKind::Local => IconName::Terminal,
                        TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp => {
                            IconName::Server
                        }
                        TransportKind::Serial => IconName::Serial,
                    };
                    rows.push(item(
                        200 + (i as u16),
                        Some(ic),
                        prof.name.clone(),
                        match prof.transport {
                            TransportKind::Local => "local",
                            TransportKind::Ssh => "ssh",
                            TransportKind::Telnet => "telnet",
                            TransportKind::RawTcp => "tcp",
                            TransportKind::Serial => "serial",
                        },
                        false,
                    ));
                }
                rows.push(TopMenuRow::Separator);
                rows.push(item(219, None, "清空最近打开列表".to_owned(), "", false));
                rows
            }
            SubMenuId::Log => vec![
                item(
                    220,
                    Some(IconName::Settings),
                    "日志设置...".to_owned(),
                    "",
                    false,
                ),
                item(
                    221,
                    Some(IconName::Folder),
                    "打开日志文件夹".to_owned(),
                    "",
                    false,
                ),
            ],
            SubMenuId::Preferences => vec![
                item(
                    230,
                    Some(IconName::Settings),
                    "设置...".to_owned(),
                    "",
                    false,
                ),
                item(231, None, "会话设置...".to_owned(), "", false),
                item(232, None, "默认会话设置...".to_owned(), "", false),
                item(233, None, "键盘快捷键...".to_owned(), "Ctrl+Shift+P", false),
                TopMenuRow::Separator,
                item(
                    234,
                    Some(IconName::Folder),
                    "配置目录...".to_owned(),
                    "",
                    false,
                ),
            ],
            SubMenuId::Zoom => vec![
                item(
                    240,
                    Some(IconName::ZoomIn),
                    "放大".to_owned(),
                    "Ctrl+=",
                    self.layout.font_size_px >= 24.0,
                ),
                item(
                    241,
                    Some(IconName::ZoomOut),
                    "缩小".to_owned(),
                    "Ctrl+-",
                    self.layout.font_size_px <= 10.0,
                ),
                TopMenuRow::Separator,
                item(
                    242,
                    None,
                    "重置缩放".to_owned(),
                    "Ctrl+0",
                    (self.layout.font_size_px - self.theme.metrics.terminal_font_size).abs() < 0.1,
                ),
            ],
        }
    }

    pub(in crate::shell) fn execute_top_menu_code(
        &mut self,
        code: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use metroterm_workspace::{GutterMode, KeyRoutingMode};
        self.close_popovers();
        match code {
            300 if self.windows.len() < 32 => self.new_window(window, cx),
            301 => self.ask_window_dialog(WindowDialog::Rename(self.current_window), window, cx),
            302 if self.windows.len() > 1 => {
                self.ask_window_dialog(WindowDialog::Close(self.current_window), window, cx)
            }
            303 if self.windows.len() > 1 => self.switch_window(
                (self.current_window + self.windows.len() - 1) % self.windows.len(),
                window,
                cx,
            ),
            304 if self.windows.len() > 1 => {
                self.switch_window((self.current_window + 1) % self.windows.len(), window, cx)
            }
            1000..=1031 => self.switch_window(usize::from(code - 1000), window, cx),
            // --- 会话 (Session) ---
            1 => {
                self.open_modal_window(ActiveModal::NewSession, cx);
            }
            2 => {
                if let Some(p) = self
                    .tabs
                    .get(self.active_tab_idx)
                    .map(|t| t.profile.clone())
                {
                    self.spawn_tab_from_profile(p, cx);
                }
            }
            3 => {
                if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                    tab.primary_view.read(cx).session.disconnect();
                    self.status_message = format!("已断开会话 {}", tab.title);
                }
            }
            4 => self.reconnect_active_tab(cx),
            6 => self.save_terminal_text(ExportKind::Visible, window, cx),
            7 => self.save_terminal_text(ExportKind::Selection, window, cx),
            14 => self.save_terminal_text(ExportKind::Retained, window, cx),
            15 => self.save_terminal_text(ExportKind::Profile, window, cx),
            17 => self.open_save_session_as(cx),
            16 => self.save_terminal_text(ExportKind::RetainedAnsi, window, cx),
            8 => {
                self.open_modal_window(ActiveModal::ProxySettings, cx);
            }
            10 | 230 => {
                self.open_modal_window(ActiveModal::Settings, cx);
            }
            11 => {
                if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                    self.request_close_tabs(vec![tab.id.clone()], window, cx);
                }
            }
            12 => {
                let ids = self.tabs.iter().map(|tab| tab.id.clone()).collect();
                self.request_close_tabs(ids, window, cx);
            }
            13 => self.request_exit(window, cx),

            // --- 视图 (View) ---
            21 => {
                self.layout.gutter_mode = match self.layout.gutter_mode {
                    GutterMode::DualTimeAndLine => GutterMode::LineNumbers,
                    GutterMode::Timestamps => GutterMode::Hidden,
                    GutterMode::LineNumbers => GutterMode::DualTimeAndLine,
                    GutterMode::Hidden => GutterMode::Timestamps,
                };
                let gm = self.layout.gutter_mode;
                for tab in &self.tabs {
                    tab.primary_view.update(cx, |v, vcx| {
                        v.gutter_mode = gm;
                        vcx.notify();
                    });
                }
            }
            22 => self.cycle_gutter_mode(cx),
            28 => {
                self.layout.highlight_keywords = !self.layout.highlight_keywords;
                let enabled = self.layout.highlight_keywords;
                for tab in &self.tabs {
                    tab.primary_view.update(cx, |v, vcx| {
                        v.highlight_keywords = enabled;
                        vcx.notify();
                    });
                }
            }
            23 => {
                self.layout.left_panel_visible = !self.layout.left_panel_visible;
                if self.layout.left_panel_visible && self.dock_panes.left.is_empty() {
                    self.dock_panes = DockWorkspacePanes::default();
                }
            }
            24 => {
                if self.layout.right_panel_visible {
                    self.layout.right_panel_visible = false;
                    self.status_message = "监视器 面板已关闭".to_owned();
                } else {
                    self.open_dock_view_in_zone(DockZone::Right, DockPanelView::Monitor);
                    self.status_message = "已打开监视器面板".to_owned();
                }
            }
            25 => {
                self.layout.footer_sender_visible = !self.layout.footer_sender_visible;
                self.layout.footer_upper_collapsed = false;
            }
            26 => self.toggle_focus_mode(window, cx),
            27 => self.request_lock(window, cx),
            29 => self.open_focus_settings(window, cx),

            // --- 模式 (Mode) ---
            30 => self.layout.terminal_fullscreen = !self.layout.terminal_fullscreen,
            31 => self.layout.key_routing = KeyRoutingMode::Remote,
            32 => self.layout.key_routing = KeyRoutingMode::Local,
            33 => self.set_theme_mode(self.layout.theme_mode.next(), cx),

            // --- 工具 (Tools) ---
            40 | 233 => {
                self.open_modal_window(ActiveModal::CommandPalette, cx);
            }
            41 => self.open_modal_window(ActiveModal::Tunnels, cx),
            42 => self.open_modal_window(ActiveModal::Snippets, cx),

            // --- 帮助 (Help) ---
            60 => self.open_modal_window(ActiveModal::About, cx),

            // --- 子菜单 (Submenus) ---
            200..=215 => {
                let idx = usize::from(code - 200);
                let prof = self
                    .recent_profile_ids
                    .iter()
                    .filter_map(|id| self.explorer.profiles.iter().find(|p| &p.id == id))
                    .nth(idx)
                    .cloned();
                if let Some(prof) = prof {
                    self.spawn_tab_from_profile(prof, cx);
                }
            }
            219 => {
                self.recent_profile_ids.clear();
                self.status_message = "最近打开列表已清空".to_owned();
                self.persist_workspaces();
            }
            220 => {
                self.status_message = "日志设置".to_owned();
                self.open_modal_window(ActiveModal::LogSettings, cx);
            }
            221 => {
                if !self.local_filer_allowed() {
                    self.status_message =
                        tr("Switch to a local terminal to access local files.").to_owned();
                    cx.notify();
                    return;
                }
                match self
                    .logger
                    .resolve_path(&self.logger.settings)
                    .and_then(|path| {
                        let dir = path
                            .parent()
                            .ok_or_else(|| std::io::Error::other("日志目录无效"))?
                            .to_path_buf();
                        std::fs::create_dir_all(&dir)?;
                        Ok(dir)
                    }) {
                    Ok(dir) => {
                        self.filer.navigate_to(&dir);
                        self.filer_path_draft = self.filer.current_dir.display().to_string();
                        self.layout.left_panel_visible = true;
                        self.status_message = format!("已在文件面板打开 {}", dir.display());
                    }
                    Err(err) => self.status_message = format!("无法打开日志目录：{err}"),
                }
            }
            234 => {
                if !self.local_filer_allowed() {
                    self.status_message =
                        tr("Switch to a local terminal to access local files.").to_owned();
                    cx.notify();
                    return;
                }
                let dir = std::env::var("HOME")
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|_| std::path::PathBuf::from("/home/user"));
                self.filer.navigate_to(&dir);
                self.filer_path_draft = self.filer.current_dir.display().to_string();
                self.layout.left_panel_visible = true;
                self.status_message = format!("已在文件面板打开 {}", dir.display());
            }
            232 => self.open_default_session_settings(cx),
            231 => {
                let profile_id = self
                    .tabs
                    .get(self.active_tab_idx)
                    .map(|tab| tab.profile.id.clone());
                if let Some(id) = profile_id.filter(|id| {
                    self.explorer
                        .profiles
                        .iter()
                        .any(|profile| &profile.id == id)
                }) {
                    self.show_profile_properties(&id, cx);
                } else {
                    self.status_message =
                        tr("The active session has no saved profile to edit.").to_owned();
                }
            }
            240 => self.update_terminal_font_size(1.0, cx),
            241 => self.update_terminal_font_size(-1.0, cx),
            242 => {
                let delta = self.theme.metrics.terminal_font_size - self.layout.font_size_px;
                self.update_terminal_font_size(delta, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn render_menu_row_element(
        &self,
        id_prefix: &'static str,
        code: u16,
        icon: Option<IconName>,
        checked: bool,
        label: String,
        shortcut: &'static str,
        submenu: Option<SubMenuId>,
        row_top_y: f32,
        content_top: f32,
        disabled: bool,
        native_parent: Option<WindowHandle<Workbench>>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let ui = &self.theme.ui;
        let is_hovered = !disabled
            && (self.hovered_menu_code == Some(code)
                || (submenu.is_some() && self.open_submenu.map(|s| s.0) == submenu));
        let hover_bg = to_hsla(Self::top_menu_hover_color(self.layout.theme_mode));
        let row_bg = if is_hovered {
            hover_bg
        } else {
            gpui::transparent_black()
        };
        let label_col = if disabled {
            to_hsla(ui.muted).opacity(0.55)
        } else if is_hovered {
            to_hsla(ui.ink_active)
        } else {
            to_hsla(ui.control_text)
        };
        let icon_col = if disabled {
            to_hsla(ui.muted).opacity(0.45)
        } else if is_hovered {
            to_hsla(ui.ink)
        } else {
            to_hsla(ui.muted)
        };
        let hint_col = if disabled {
            to_hsla(ui.muted).opacity(0.45)
        } else {
            to_hsla(ui.muted)
        };
        // Measure the actual row rather than accumulating layout guesses: borders,
        // scale factors and separators can otherwise shift the child menu.
        let row_bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let bounds_probe = row_bounds.clone();
        let hover_bounds = row_bounds.clone();

        create_menu_row((id_prefix, usize::from(code)), row_bg)
            .child(
                canvas(
                    move |bounds, _, _| bounds_probe.set(Some(bounds)),
                    |_, (), _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .when(!disabled, |el| {
                el.cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                        if *hovered {
                            let prev_code = this.hovered_menu_code;
                            this.hovered_menu_code = Some(code);
                            let mut changed = prev_code != Some(code);
                            if matches!(id_prefix, "top-menu-item" | "session-menu-item") {
                                let actual_top = hover_bounds.get().map_or(row_top_y, |bounds| {
                                    bounds.origin.y / px(1.0) - content_top
                                });
                                let target_sub =
                                    submenu.map(|s| (s, actual_top - MENU_SUBMENU_RAISE));
                                if this.open_submenu != target_sub {
                                    this.open_submenu = target_sub;
                                    this.native_submenu_generation =
                                        this.native_submenu_generation.wrapping_add(1);
                                    if let (Some(parent), Some(sub_id), Some(bounds)) =
                                        (native_parent, submenu, hover_bounds.get())
                                    {
                                        this.show_native_submenu(
                                            sub_id, bounds, window, parent, cx,
                                        );
                                    }
                                    changed = true;
                                }
                            }
                            if changed {
                                cx.notify();
                            }
                        } else if this.hovered_menu_code == Some(code) {
                            this.hovered_menu_code = None;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(sub_id) = submenu {
                            if this.open_submenu.map(|s| s.0) == Some(sub_id) {
                                this.open_submenu = None;
                            } else {
                                let actual_top = row_bounds.get().map_or(row_top_y, |bounds| {
                                    bounds.origin.y / px(1.0) - content_top
                                });
                                this.open_submenu = Some((sub_id, actual_top - MENU_SUBMENU_RAISE));
                            }
                            this.native_submenu_generation =
                                this.native_submenu_generation.wrapping_add(1);
                            if let (Some(parent), Some(bounds)) = (native_parent, row_bounds.get())
                            {
                                if this.open_submenu.is_some() {
                                    this.show_native_submenu(sub_id, bounds, window, parent, cx);
                                }
                            }
                            cx.notify();
                        } else if let Some(parent) = native_parent {
                            let generation = this.menu_anim_seq;
                            cx.defer(move |app| {
                                let _ = parent.update(app, |wb, parent_window, cx| {
                                    if wb.open_menu.is_some() && wb.menu_anim_seq == generation {
                                        wb.execute_top_menu_code(code, parent_window, cx);
                                    }
                                });
                            });
                        } else {
                            this.execute_top_menu_code(code, window, cx);
                        }
                    }))
            })
            .when(disabled, |el| el.cursor_default())
            .child(
                // Fixed 14×14 left icon / check column so all labels share one exact X axis (`image-5.png`)
                div()
                    .w(px(14.0))
                    .h(px(14.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when_some(icon, |slot, ic| slot.child(create_icon(ic, 14.0, icon_col)))
                    .when(icon.is_none() && checked, |slot| {
                        if (1000..=1031).contains(&code) {
                            slot.child(div().w(px(5.0)).h(px(5.0)).bg(to_hsla(ui.control_focus)))
                        } else {
                            slot.child(create_icon(IconName::Check, 13.0, to_hsla(ui.ink)))
                        }
                    }),
            )
            .child(
                div()
                    .ml(px(8.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(metroterm_ui::ui_text_size(12.0))
                    .text_color(label_col)
                    .child(
                        if (200..206).contains(&code) || (1000..=1031).contains(&code) {
                            label
                        } else {
                            tr_legacy(&label).to_owned()
                        },
                    ),
            )
            .when(!shortcut.is_empty(), |el| {
                el.child(
                    div()
                        .ml(px(12.0))
                        .font_family(self.mono_font_family.clone())
                        .text_size(metroterm_ui::ui_text_size(11.0))
                        .text_color(hint_col)
                        .child(shortcut),
                )
            })
            .when(submenu.is_some(), |el| {
                el.child(
                    div()
                        .ml(px(8.0))
                        .w(px(12.0))
                        .flex()
                        .items_center()
                        .justify_end()
                        .child(create_icon(IconName::ChevronRight, 12.0, icon_col)),
                )
            })
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn render_top_menu_dropdown(
        &self,
        menu: TopMenu,
        win_w: f32,
        win_h: f32,
        content_top: f32,
        widths: [f32; 6],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = &self.theme.ui;
        let base_top = self.theme.metrics.menu_bar_height
            + if self.native_decorations_active {
                0.0
            } else {
                self.theme.metrics.window_chrome_height
            }
            + 4.0;
        let rows = self.build_top_menu_rows(menu);
        let menu_w = self.menu_popup_width(&rows, window, win_w);
        let menu_index = TopMenu::ALL
            .iter()
            .position(|item| *item == menu)
            .unwrap_or(0);
        let left_offset =
            top_menu_left(&widths, menu_index).clamp(4.0, (win_w - menu_w - 4.0).max(4.0));

        let mut y_cursor = base_top + MENU_PANEL_PADDING + 1.0;
        let mut row_elements: Vec<AnyElement> = Vec::with_capacity(rows.len());

        for row in rows {
            match row {
                TopMenuRow::Separator => {
                    y_cursor += MENU_SEPARATOR_HEIGHT;
                    row_elements.push(create_menu_separator(ui).into_any_element());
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
                    let row_top = y_cursor;
                    y_cursor += MENU_ROW_HEIGHT;
                    row_elements.push(
                        self.render_menu_row_element(
                            if menu == TopMenu::Session {
                                "session-menu-item"
                            } else {
                                "top-menu-item"
                            },
                            code,
                            icon,
                            checked,
                            label,
                            shortcut,
                            submenu,
                            row_top,
                            content_top,
                            disabled,
                            None,
                            cx,
                        )
                        .into_any_element(),
                    );
                }
            }
        }

        let anim_seq = self.menu_anim_seq;
        let main_panel = metroterm_ui::create_menu_panel("top-menu-dropdown", ui)
            .occlude()
            .absolute()
            .top(px(base_top))
            .left(px(left_offset))
            .w(px(menu_w))
            .shadow(Self::floating_menu_shadows(ui))
            .h(px(top_menu_height_at_scale(
                &self.build_top_menu_rows(menu),
                window.scale_factor(),
            )
            .min((win_h - base_top - 4.0).max(80.0))))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                metroterm_ui::create_menu_scroll_content("top-menu-scroll").children(row_elements),
            )
            .with_animation(
                ("top-menu-anim", anim_seq),
                Animation::new(Duration::from_millis(120)).with_easing(|t| 1.0 - (1.0 - t).powi(4)),
                move |el, delta| el.opacity(0.25 + 0.75 * delta),
            );

        let sub_panel_opt = self.open_submenu.map(|(sub_id, sub_top)| {
            let sub_rows = self.build_submenu_rows(sub_id);
            let sub_width = self.menu_popup_width(&sub_rows, window, win_w);
            let right = left_offset + menu_w;
            let sub_left = if right + sub_width + 4.0 <= win_w {
                right
            } else {
                (left_offset - sub_width).max(4.0)
            };
            let sub_height = top_menu_height_at_scale(&sub_rows, window.scale_factor());
            let sub_top = sub_top
                .max(base_top)
                .min((win_h - sub_height - 4.0).max(base_top));
            let mut sub_elements: Vec<AnyElement> = Vec::with_capacity(sub_rows.len());
            for srow in sub_rows {
                match srow {
                    TopMenuRow::Separator => {
                        sub_elements.push(create_menu_separator(ui).into_any_element());
                    }
                    TopMenuRow::Item {
                        code,
                        icon,
                        checked,
                        label,
                        shortcut,
                        submenu: _,
                        disabled,
                    } => {
                        sub_elements.push(
                            self.render_menu_row_element(
                                "top-submenu-item",
                                code,
                                icon,
                                checked,
                                label,
                                shortcut,
                                None,
                                sub_top,
                                content_top,
                                disabled,
                                None,
                                cx,
                            )
                            .into_any_element(),
                        );
                    }
                }
            }
            metroterm_ui::create_menu_panel("top-submenu-dropdown", ui)
                .occlude()
                .absolute()
                .top(px(sub_top))
                .left(px(sub_left))
                .w(px(sub_width))
                .shadow(Self::floating_menu_shadows(ui))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .children(sub_elements)
        });

        div()
            .id("top-menu-layer-wrap")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(main_panel)
            .when_some(sub_panel_opt, |el, sub_panel| el.child(sub_panel))
            .into_any_element()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) struct FocusButtonColors {
    base: ColorRgba,
    hover: ColorRgba,
    pressed: ColorRgba,
    ink: ColorRgba,
    hover_ink: ColorRgba,
}

/// A selected focus button keeps its accent and matching foreground on every pointer state.
pub(in crate::shell) fn focus_button_colors(
    ui: &UiTokens,
    accent: ColorRgba,
    selected: bool,
) -> FocusButtonColors {
    if selected {
        FocusButtonColors {
            base: accent,
            hover: ui.primary_button_hover_bg,
            pressed: accent,
            ink: ui.primary_button_ink,
            hover_ink: ui.primary_button_ink,
        }
    } else {
        FocusButtonColors {
            base: ColorRgba::rgba(0x00000000),
            hover: ui.hover,
            pressed: ui.active,
            ink: ui.menu_item_ink,
            hover_ink: ui.ink,
        }
    }
}

// Shape with the same font and size used by the rendered menu, including fallback glyphs.
pub(in crate::shell) fn menu_text_width(
    window: &Window,
    text: &str,
    family: SharedString,
    size: f32,
) -> f32 {
    text.lines()
        .map(|line| {
            let run = TextRun {
                len: line.len(),
                font: gpui::font(family.clone()),
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(SharedString::from(line.to_owned()), px(size), &[run], None)
                .width()
                / px(1.0)
        })
        .fold(0.0, f32::max)
}

pub(in crate::shell) fn top_menu_left(widths: &[f32; 6], index: usize) -> f32 {
    MENU_BAR_LEFT + widths[..index].iter().sum::<f32>() + index as f32 * MENU_BAR_GAP
}

/// Explorer context menu rows. `None` labels are separators.
pub(in crate::shell) fn explorer_context_rows(
    target: &ExplorerTarget,
    favorite: bool,
) -> Vec<(Option<IconName>, &'static str, u8)> {
    match target {
        ExplorerTarget::Folder(_) => vec![
            (Some(IconName::Plus), "新建会话…", 0),
            (Some(IconName::FolderPlus), "新建文件夹…", 1),
            (None, "", 99),
            (Some(IconName::Copy), "复制副本", 2),
            (Some(IconName::Rename), "重命名…", 3),
            (Some(IconName::Trash), "删除…", 4),
        ],
        ExplorerTarget::Profile(_) => vec![
            (Some(IconName::Terminal), "打开新终端", 0),
            (
                Some(if favorite {
                    IconName::StarFilled
                } else {
                    IconName::Star
                }),
                if favorite {
                    "取消收藏"
                } else {
                    "添加到收藏"
                },
                1,
            ),
            (None, "", 99),
            (Some(IconName::Copy), "复制副本", 2),
            (Some(IconName::Rename), "重命名…", 3),
            (Some(IconName::Trash), "删除…", 4),
            (None, "", 98),
            (Some(IconName::Settings), "属性…", 5),
        ],
    }
}

/// Terminal tab context menu rows shared by the in-window and native popups.
pub(in crate::shell) fn terminal_tab_context_rows(
    can_restore: bool,
    can_move: bool,
) -> [(usize, Option<IconName>, &'static str, &'static str, bool); 10] {
    [
        (0, Some(IconName::Rename), "Rename tab…", "", true),
        (1, None, "Restore default name", "", can_restore),
        (
            2,
            Some(IconName::SplitRow),
            "Split Left / Right",
            "Ctrl+B %",
            true,
        ),
        (
            3,
            Some(IconName::SplitColumn),
            "Split Top / Bottom",
            "Ctrl+B \"",
            true,
        ),
        (4, None, "Move Tab to New Pane", "Ctrl+B !", can_move),
        (5, Some(IconName::Refresh), "Reconnect", "", true),
        (6, Some(IconName::Unplug), "Disconnect", "", true),
        (7, Some(IconName::Close), "Close tab", "Ctrl+Shift+W", true),
        (8, None, "Close other tabs", "", can_move),
        (9, None, "Close all tabs", "", true),
    ]
}

/// Shared chrome for a Filer row-context menu row: always icon, dimmed when
/// disabled. Callers chain `.on_click(...)`.
pub(in crate::shell) fn filer_context_row(
    id: (&'static str, usize),
    icon: IconName,
    label: &'static str,
    hint: &'static str,
    enabled: bool,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    create_menu_row(id, gpui::transparent_black())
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
}

/// Shared chrome for a pane-switch row: 14x14 check slot (6x6 `menu_check`
/// dot) plus a plain label. Callers chain padding/`.on_click(...)`.
pub(in crate::shell) fn pane_switch_row(
    id: (&'static str, usize),
    checked: bool,
    label: gpui::SharedString,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    create_menu_row(id, gpui::transparent_black())
        .gap(px(8.0))
        .cursor_pointer()
        .hover(|s| s.bg(to_hsla(ui.menu_hover)))
        .child(
            div()
                .w(px(14.0))
                .h(px(14.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .when(checked, |slot| {
                    slot.child(div().w(px(6.0)).h(px(6.0)).bg(to_hsla(ui.menu_check)))
                }),
        )
        .child(
            div()
                .text_size(metroterm_ui::ui_text_size(11.5))
                .text_color(to_hsla(ui.ink))
                .child(label),
        )
}

/// Shared chrome for a tab-style context-menu row: optional icon slot, label
/// and hint; disabled rows dim to `stepper_disabled`. Callers chain
/// `.on_click(...)` and wrap separators.
pub(in crate::shell) fn tab_menu_row(
    id: (&'static str, usize),
    icon: Option<IconName>,
    label: &'static str,
    hint: &'static str,
    enabled: bool,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    let color = if enabled { ui.ink } else { ui.stepper_disabled };
    let muted = if enabled {
        ui.muted
    } else {
        ui.stepper_disabled
    };
    create_menu_row(id, gpui::transparent_black())
        .pr(px(10.0))
        .gap(px(8.0))
        .when(enabled, |el| {
            el.cursor_pointer()
                .hover(|style| style.bg(to_hsla(ui.menu_hover)))
        })
        .child(
            div()
                .w(px(14.0))
                .flex_shrink_0()
                .when_some(icon, |el, icon| {
                    el.child(create_icon(icon, 14.0, to_hsla(muted)))
                }),
        )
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
}

/// Right-click menu rows for a row in the Sessions panel: rename, reconnect,
/// disconnect and close reuse the terminal-tab context action codes.
pub(in crate::shell) fn session_list_context_rows()
-> [(usize, Option<IconName>, &'static str, &'static str, bool); 4] {
    [
        (0, Some(IconName::Rename), "Rename tab…", "", false),
        (5, Some(IconName::Refresh), "Reconnect", "", false),
        (6, Some(IconName::Unplug), "Disconnect", "", false),
        (7, Some(IconName::Close), "Close tab", "Ctrl+Shift+W", true),
    ]
}

pub(in crate::shell) fn monitor_context_rows()
-> [(IconName, &'static str, &'static str, MonitorProcessAction); 5] {
    [
        (
            IconName::Stop,
            "停止 (SIGTERM)",
            "Del",
            MonitorProcessAction::Terminate,
        ),
        (
            IconName::Close,
            "强制结束 (SIGKILL)",
            "Shift+Del",
            MonitorProcessAction::Kill,
        ),
        (
            IconName::Copy,
            "复制 PID",
            "",
            MonitorProcessAction::CopyPid,
        ),
        (
            IconName::Copy,
            "复制名称",
            "",
            MonitorProcessAction::CopyName,
        ),
        (
            IconName::Copy,
            "复制命令行",
            "",
            MonitorProcessAction::CopyCommand,
        ),
    ]
}

pub(in crate::shell) fn popup_menu_height(rows: usize, separators: usize) -> f32 {
    metroterm_ui::create_menu_panel_height(rows, separators)
}

pub(in crate::shell) fn popup_menu_height_at_scale(
    rows: usize,
    separators: usize,
    scale: f32,
) -> f32 {
    metroterm_ui::create_menu_panel_height_at_scale(rows, separators, scale)
}

pub(in crate::shell) fn top_menu_height_at_scale(rows: &[TopMenuRow], scale: f32) -> f32 {
    let count = rows
        .iter()
        .filter(|row| matches!(row, TopMenuRow::Item { .. }))
        .count();
    popup_menu_height_at_scale(count, rows.len() - count, scale)
}

#[cfg(test)]
pub(in crate::shell) fn top_menu_height(rows: &[TopMenuRow]) -> f32 {
    let count = rows
        .iter()
        .filter(|row| matches!(row, TopMenuRow::Item { .. }))
        .count();
    popup_menu_height(count, rows.len() - count)
}

pub(in crate::shell) fn terminal_text_context_rows(
    selected: bool,
    line: bool,
) -> [TerminalTextMenuRow; 16] {
    use IconName as I;
    [
        (0, Some(I::Copy), "Copy", "Ctrl+Shift+C", selected, false),
        (1, None, "Paste", "Ctrl+Shift+V", true, false),
        (2, None, "Paste Selection", "", selected, false),
        (3, None, "Copy Line", "", line, false),
        (4, None, "Select All", "", true, false),
        (6, Some(I::Search), "Find…", "Ctrl+F", true, false),
        (
            7,
            Some(I::Trash),
            "Clear Scrollback",
            "Ctrl+Shift+L",
            true,
            true,
        ),
        (
            5,
            Some(I::Send),
            "Send Selection to Sender",
            "",
            selected,
            true,
        ),
        (8, None, "Save Selection As…", "", selected, false),
        (9, Some(I::Save), "Save Output As…", "", true, false),
        (10, None, "Save Output As ANSI…", "", true, false),
        (11, None, "Duplicate Session", "", true, true),
        (12, Some(I::Refresh), "Reconnect Session", "", true, false),
        (13, Some(I::Unplug), "Disconnect Session", "", true, false),
        (
            14,
            Some(I::SplitRow),
            "Split Left / Right",
            "Ctrl+B %",
            true,
            true,
        ),
        (
            15,
            Some(I::SplitColumn),
            "Split Top / Bottom",
            "Ctrl+B \"",
            true,
            false,
        ),
    ]
    .map(
        |(action, icon, label, hint, enabled, separator_before)| TerminalTextMenuRow {
            action,
            icon,
            label,
            hint,
            enabled,
            separator_before,
        },
    )
}

pub(in crate::shell) fn terminal_text_context_height() -> f32 {
    let rows = terminal_text_context_rows(true, true);
    popup_menu_height(
        rows.len(),
        rows.iter().filter(|row| row.separator_before).count(),
    )
}

// Size from shaped localized labels and shortcuts, with room for the icon column.
pub(in crate::shell) fn terminal_text_context_width(window: &Window) -> f32 {
    let family = Workbench::ui_font_family(window);
    terminal_text_context_rows(true, true)
        .iter()
        .map(|row| {
            menu_text_width(
                window,
                tr(row.label),
                family.clone(),
                metroterm_ui::ui_text_size(12.0) / px(1.0),
            ) + menu_text_width(
                window,
                row.hint,
                family.clone(),
                metroterm_ui::ui_text_size(11.0) / px(1.0),
            ) + 48.0 // outer border, padding, icon slot, and shortcut gap
        })
        .fold(240.0_f32, f32::max)
        .ceil()
}

/// Clear only the prefix event itself; later status messages must survive cancellation.
pub(in crate::shell) fn clear_shortcut_status(message: &mut String) {
    if message == "Ctrl+B" {
        message.clear();
    }
}

#[cfg(test)]
mod focus_button_tests {
    use super::*;

    fn contrast(a: ColorRgba, b: ColorRgba) -> f32 {
        fn luminance(c: ColorRgba) -> f32 {
            let channel = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
        }
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn selected_focus_button_remains_distinct_and_legible_when_hovered_and_pressed() {
        for mode in MetroThemeMode::ALL {
            let theme = MetroTheme::for_mode(mode);
            let ui = &theme.ui;
            let accent = ui.session_tab_top_accent.unwrap_or(ui.primary_button_bg);
            let selected = focus_button_colors(ui, accent, true);
            assert_eq!(selected.base, accent);
            assert_eq!(selected.hover, ui.primary_button_hover_bg);
            assert_ne!(
                selected.hover, selected.base,
                "{mode:?} hover needs feedback"
            );
            assert_eq!(selected.pressed, accent);
            assert_eq!(selected.hover_ink, selected.ink);
            for background in [selected.base, selected.hover, selected.pressed] {
                assert!(
                    contrast(selected.ink, background) >= 4.5,
                    "{mode:?} low focus-button contrast"
                );
            }
            let normal = focus_button_colors(ui, accent, false);
            assert_eq!(normal.base.a, 0);
            assert_eq!(normal.hover, ui.hover);
            assert_eq!(normal.pressed, ui.active);
            assert_eq!(normal.ink, ui.menu_item_ink);
            assert_eq!(normal.hover_ink, ui.ink);
        }
    }
}
