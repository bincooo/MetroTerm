//! 菜单行数据构建：会话菜单、窗口菜单、顶部菜单与子菜单的行。

use super::*;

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
                term_ui::ui_text_size(11.5) / px(1.0),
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
                    i18n(label)
                };
                let label_w = menu_text_width(
                    window,
                    visible,
                    family.clone(),
                    term_ui::ui_text_size(12.0) / px(1.0),
                );
                let shortcut_w = if shortcut.is_empty() {
                    0.0
                } else {
                    12.0 + menu_text_width(
                        window,
                        shortcut,
                        self.mono_font_family.clone(),
                        term_ui::ui_text_size(11.0) / px(1.0),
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
                        let is_open = self.menu_state.open_menu == Some(menu);
                        let bounds_probe = self.menu_state.top_menu_bounds[idx].clone();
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
                                .text_size(term_ui::ui_text_size(11.5))
                                .font_weight(gpui::FontWeight::NORMAL)
                                .text_color(to_hsla(ui.menu_item_ink))
                                .hover(move |s| s.bg(menu_hover))
                                .active(|s| s.bg(to_hsla(ui.active)))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.active_popover = None;
                                    let next = if this.menu_state.open_menu == Some(menu) {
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
                            i18n_args("{menu} menu", &[("menu", i18n(menu.label_en()))]),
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
                        i18n("Command palette (Ctrl+Shift+P)"),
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
                            .text_size(term_ui::ui_text_size(11.5))
                            .text_color(to_hsla(ui.menu_item_ink))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_popovers();
                                if this.is_dock_view_visible(DockPanelView::Tunnels) {
                                    this.layout.right_panel_visible = false;
                                    this.status_message = "Tunnels panel closed".to_owned();
                                } else {
                                    this.open_dock_view_in_zone(
                                        DockZone::Right,
                                        DockPanelView::Tunnels,
                                        cx,
                                    );
                                    this.status_message = "SSH tunnel panel opened".to_owned();
                                }
                                cx.notify();
                            }))
                            .child(create_icon(
                                IconName::Tunnel,
                                14.0,
                                to_hsla(ui.menu_item_ink),
                            ))
                            .child(i18n("Tunnels")),
                        i18n("SSH forwarding tunnels"),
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
                            .text_size(term_ui::ui_text_size(11.5))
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
                            .child(i18n("Focus mode")),
                        i18n(if self.layout.focus_mode {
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

    pub(in crate::shell) fn build_top_menu_rows(&self, menu: TopMenu, cx: &App) -> Vec<TopMenuRow> {
        if menu == TopMenu::Window {
            return Self::window_menu_rows(&self.windows, self.current_window);
        }
        let mut rows = Self::top_menu_rows(menu, &self.layout, !self.tabs.is_empty());
        if menu == TopMenu::Session {
            let has_recent = self.explorer_panel.read(cx).has_recent_profiles();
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
        use term_workspace::{GutterMode, KeyRoutingMode};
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
                    item(20, None, false, "Zoom", "", Some(SubMenuId::Zoom), !has_tab),
                    TopMenuRow::Separator,
                    item(21, None, show_time, "Show time", "", None, false),
                    item(
                        22,
                        None,
                        show_line,
                        "Show line number",
                        "Ctrl+Shift+G",
                        None,
                        false,
                    ),
                    item(
                        28,
                        None,
                        layout.highlight_keywords,
                        "Highlight keywords",
                        "",
                        None,
                        false,
                    ),
                    TopMenuRow::Separator,
                    item(
                        26,
                        Some(IconName::Focus),
                        layout.focus_mode,
                        "Focus mode",
                        "Ctrl+Shift+F",
                        None,
                        false,
                    ),
                    item(29, None, false, "Focus mode settings…", "", None, false),
                    item(
                        27,
                        Some(IconName::Lock),
                        false,
                        "Lock screen",
                        "",
                        None,
                        false,
                    ),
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
                    "Full screen",
                    "F11",
                    None,
                    false,
                ),
                TopMenuRow::Separator,
                item(
                    31,
                    None,
                    layout.key_routing == KeyRoutingMode::Remote,
                    "Remote mode",
                    "",
                    None,
                    false,
                ),
                item(
                    32,
                    None,
                    layout.key_routing == KeyRoutingMode::Local,
                    "Local mode",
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
                    "Command palette...",
                    "Ctrl+Shift+P",
                    None,
                    false,
                ),
                item(
                    42,
                    Some(IconName::Terminal),
                    false,
                    "Command snippets...",
                    "",
                    None,
                    false,
                ),
                item(
                    41,
                    Some(IconName::Tunnel),
                    false,
                    "Tunnels...",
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
                    "About MetroTerm...",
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

    pub(in crate::shell) fn build_submenu_rows(&self, sub: SubMenuId, cx: &App) -> Vec<TopMenuRow> {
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
                let recent = self.explorer_panel.read(cx).recent_profiles();
                for (i, prof) in recent.into_iter().enumerate() {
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
                rows.push(item(219, None, "Clear recent list".to_owned(), "", false));
                rows
            }
            SubMenuId::Log => vec![
                item(
                    220,
                    Some(IconName::Settings),
                    "Log settings...".to_owned(),
                    "",
                    false,
                ),
                item(
                    221,
                    Some(IconName::Folder),
                    "Open log folder".to_owned(),
                    "",
                    false,
                ),
            ],
            SubMenuId::Preferences => vec![
                item(
                    230,
                    Some(IconName::Settings),
                    "Settings...".to_owned(),
                    "",
                    false,
                ),
                item(231, None, "Session settings...".to_owned(), "", false),
                item(
                    232,
                    None,
                    "Default session settings...".to_owned(),
                    "",
                    false,
                ),
                item(
                    233,
                    None,
                    "Keyboard shortcuts...".to_owned(),
                    "Ctrl+Shift+P",
                    false,
                ),
                TopMenuRow::Separator,
                item(
                    234,
                    Some(IconName::Folder),
                    "Configuration folder...".to_owned(),
                    "",
                    false,
                ),
            ],
            SubMenuId::Zoom => vec![
                item(
                    240,
                    Some(IconName::ZoomIn),
                    "Zoom in".to_owned(),
                    "Ctrl+=",
                    self.layout.font_size_px >= 24.0,
                ),
                item(
                    241,
                    Some(IconName::ZoomOut),
                    "Zoom out".to_owned(),
                    "Ctrl+-",
                    self.layout.font_size_px <= 10.0,
                ),
                TopMenuRow::Separator,
                item(
                    242,
                    None,
                    "Reset zoom".to_owned(),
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
        use term_workspace::{GutterMode, KeyRoutingMode};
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
                    self.status_message =
                        i18n_args("Disconnected session {title}", &[("title", &tab.title)]);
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
                    self.status_message = "Monitor panel closed".to_owned();
                } else {
                    self.open_dock_view_in_zone(DockZone::Right, DockPanelView::Monitor, cx);
                    self.status_message = "Monitor panel opened".to_owned();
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
                    .explorer_panel
                    .read(cx)
                    .recent_profiles()
                    .into_iter()
                    .nth(idx);
                if let Some(prof) = prof {
                    self.spawn_tab_from_profile(prof, cx);
                }
            }
            219 => {
                self.explorer_panel.update(cx, |panel, pcx| {
                    panel.clear_recent_profiles(pcx);
                });
                self.status_message = "Recent list cleared".to_owned();
                self.persist_workspaces(cx);
            }
            220 => {
                self.status_message = "Log settings".to_owned();
                self.open_modal_window(ActiveModal::LogSettings, cx);
            }
            221 => {
                if !self.filer_local_allowed(cx) {
                    self.status_message =
                        i18n("Switch to a local terminal to access local files.").to_owned();
                    cx.notify();
                    return;
                }
                match self
                    .logger
                    .resolve_path(&self.logger.settings)
                    .and_then(|path| {
                        let dir = path
                            .parent()
                            .ok_or_else(|| std::io::Error::other("Invalid log directory"))?
                            .to_path_buf();
                        std::fs::create_dir_all(&dir)?;
                        Ok(dir)
                    }) {
                    Ok(dir) => {
                        self.filer_navigate_to(dir.clone(), cx);
                        self.layout.left_panel_visible = true;
                        self.status_message = i18n_args(
                            "Opened in file panel: {path}",
                            &[("path", &dir.display().to_string())],
                        );
                    }
                    Err(err) => {
                        self.status_message = i18n_args(
                            "Could not open log directory: {err}",
                            &[("err", &err.to_string())],
                        )
                    }
                }
            }
            234 => {
                if !self.filer_local_allowed(cx) {
                    self.status_message =
                        i18n("Switch to a local terminal to access local files.").to_owned();
                    cx.notify();
                    return;
                }
                let dir = std::env::var("HOME")
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|_| std::path::PathBuf::from("/home/user"));
                self.filer_navigate_to(dir.clone(), cx);
                self.layout.left_panel_visible = true;
                self.status_message = i18n_args(
                    "Opened in file panel: {path}",
                    &[("path", &dir.display().to_string())],
                );
            }
            232 => self.open_default_session_settings(cx),
            231 => {
                let profile_id = self
                    .tabs
                    .get(self.active_tab_idx)
                    .map(|tab| tab.profile.id.clone());
                if let Some(id) = profile_id.filter(|id| self.explorer_profile(cx, id).is_some()) {
                    self.show_profile_properties(&id, cx);
                } else {
                    self.status_message =
                        i18n("The active session has no saved profile to edit.").to_owned();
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
}
