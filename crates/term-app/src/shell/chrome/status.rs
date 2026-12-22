use super::*;

impl Workbench {
    pub(in crate::shell) fn render_status_bar(
        &self,
        win_w: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;

        let (cols, rows, cur_r, cur_c) = self
            .tabs
            .get(self.active_tab_idx)
            .map(|t| {
                let snap = &t.primary_view.read(cx).snapshot;
                (
                    snap.size.cols,
                    snap.size.rows,
                    snap.cursor_logical_line(),
                    snap.cursor.col + 1,
                )
            })
            .unwrap_or((120, 34, 1, 1));

        let theme_icon = match self.layout.theme_mode {
            MetroThemeMode::Dark => IconName::Moon,
            MetroThemeMode::Light => IconName::Sun,
            MetroThemeMode::Gold => IconName::Crown,
        };

        if self
            .scrolls
            .status_workspace_active
            .replace(Some(self.current_window))
            != Some(self.current_window)
        {
            self.scrolls
                .status_workspace_scroll
                .scroll_to_item(self.current_window);
        }
        let workspace_scroll = self.scrolls.status_workspace_scroll.clone();

        div()
            .h(px(m.status_bar_height))
            .w_full()
            .overflow_hidden()
            .flex_shrink_0()
            .bg(to_hsla(ui.status_bar_bg))
            .border_t_1()
            .border_color(to_hsla(ui.status_bar_line))
            .px(px(10.0))
            .flex()
            .items_center()
            .justify_between()
            .text_size(term_ui::ui_text_size(11.0))
            .text_color(to_hsla(ui.status_bar_ink))
            .child(
                // Left: Activity waveform SVG + status message
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(create_icon(
                        IconName::Activity,
                        15.0,
                        to_hsla(ui.status_bar_ink),
                    ).flex_shrink_0())
                    .child(
                        div().min_w_0().overflow_hidden().whitespace_nowrap()
                            .when(self.status_message == "Ctrl+B" && self.tmux_prefix.pending.is_some(), |el| el.child(create_status_shortcut_badge("Ctrl+B", ui)))
                            .when(self.status_message != "Ctrl+B" || self.tmux_prefix.pending.is_none(), |el| el.child(i18n(&self.status_message).to_owned())),
                    ),
            )
            .child(
                // Right: 窗口 Cols×Rows | Ln R, Ch C | 本地模式 | Lock SVG | Theme SVG
                div()
                    .min_w_0()
                    .max_w(px((win_w - 120.0).max(0.0)))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .child(
                        div()
                            .h_full()
                            .min_w_0()
                            .flex_shrink_1()
                            .flex()
                            .items_center()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .id("status-workspace-scroll")
                                    .h_full()
                                    .min_w_0()
                                    .max_w(px(term_ui::create_status_workspace_width_limit(win_w)))
                                    .overflow_x_scroll()
                                    .track_scroll(&self.scrolls.status_workspace_scroll)
                                    .on_scroll(cx.listener(move |_, ev: &ScrollEvent, _, cx| {
                                        let (dx, dy) = match ev.delta {
                                            ScrollDelta::Lines(pt) => (pt.x * 32.0, pt.y * 32.0),
                                            ScrollDelta::Pixels(pt) => (pt.x / px(1.0), pt.y / px(1.0)),
                                        };
                                        let delta = if dx.abs() > 0.1 { dx } else { dy };
                                        if delta.abs() > 0.1 {
                                            let current = workspace_scroll.offset();
                                            let max_x = workspace_scroll.max_offset().x / px(1.0);
                                            workspace_scroll.set_offset(point(px(((current.x / px(1.0)) + delta).clamp(-max_x, 0.0)), current.y));
                                            cx.stop_propagation();
                                            cx.notify();
                                        }
                                    }))
                                    .flex()
                                    .items_center()
                                    .children(
                                self.windows
                                    .iter()
                                    .enumerate()
                                    .filter(|_| self.windows.len() > 1)
                                    .map(|(idx, item)| {
                                        let active = idx == self.current_window;
                                        let drag_color = to_hsla(ui.control_focus);
                                    div()
                                        .id(("status-window", idx))
                                        .drag_over::<TerminalTabDrag>(move |style, drag, _, _| {
                                            if drag.workspace != idx { style.border_b_2().border_color(drag_color) } else { style }
                                        })
                                        .on_drop(cx.listener(move |this, drag: &TerminalTabDrag, window, cx| {
                                            cx.stop_propagation(); this.move_tab_to_workspace(drag, idx, window, cx);
                                        }))
                                        .h(px(23.0))
                                        .px(px(8.0))
                                        .flex_shrink_0()
                                        .whitespace_nowrap()
                                        .flex()
                                        .items_center()
                                        .bg(if active {
                                            to_hsla(ui.active)
                                        } else {
                                            gpui::transparent_black()
                                        })
                                        .text_color(to_hsla(if active { ui.ink } else { ui.muted }))
                                        .hover(|s| s.bg(to_hsla(ui.hover)))
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(
                                                move |this, ev: &MouseDownEvent, window, cx| {
                                                    cx.stop_propagation();
                                                    if ev.click_count >= 2 {
                                                        this.ask_window_dialog(
                                                            WindowDialog::Rename(idx),
                                                            window,
                                                            cx,
                                                        );
                                                    } else {
                                                        this.switch_window(idx, window, cx);
                                                    }
                                                },
                                            ),
                                        )
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                                cx.stop_propagation();
                                                this.menu_state.window_menu_x = ev.position.x / px(1.0);
                                                this.menu_state.window_menu_y = ev.position.y / px(1.0);
                                                let kind = FloatingPopover::WindowMenu(idx);
                                                this.toggle_popover(kind);
                                                this.show_workbench_popup(kind, window, cx);
                                                cx.notify();
                                            }),
                                        )
                                        .child(item.name.clone())
                                    }),
                                    ),
                            )

                    )
                    .child(if self.language == Language::English {
                        format!("Window {cols}×{rows}")
                    } else {
                        i18n_args("Window {cols}×{rows}", &[("cols", &cols.to_string()), ("rows", &rows.to_string())])
                    })
                    .child(format!("Ln {cur_r}, Ch {cur_c}"))
                    .child(with_metro_tooltip(
                        div()
                            .id("status-key-mode")
                            .px(px(5.0))
                            .h(px(20.0))
                            .flex()
                            .items_center()
                            .hover(|s| s.bg(to_hsla(ui.hover)))
                            .cursor_pointer()
                            .text_color(to_hsla(ui.status_bar_ink))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.layout.key_routing = this.layout.key_routing.toggle();
                                cx.notify();
                            }))
                            .child(i18n(self.layout.key_routing.label())),
                        i18n("Switch shortcut routing mode"),
                        ui,
                    ))
                    .child(
                        create_icon_button(
                            "status-lock",
                            IconName::Lock,
                            14.5,
                            24.0,
                            20.0,
                            to_hsla(ui.status_bar_ink),
                            to_hsla(ui.hover),
                            i18n("Lock screen (right-click to set password)"),
                            ui,
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_lock_setup(window, cx);
                            }),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.request_lock(window, cx))),
                    )
                    .child(
                        create_icon_button(
                            "status-theme",
                            theme_icon,
                            14.5,
                            24.0,
                            20.0,
                            to_hsla(ui.status_theme_ink),
                            to_hsla(ui.hover),
                            i18n_args("Switch interface theme (current: {theme})", &[("theme", i18n(if self.layout.theme_mode == MetroThemeMode::Gold { "Gold theme" } else { self.layout.theme_mode.label() }))]),
                            ui,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let next = this.layout.theme_mode.next();
                            this.set_theme_mode(next, cx);
                        })),
                    ),
            )
    }
}

pub(in crate::shell) fn session_status_label(
    state: SessionRuntimeState,
    local: bool,
    real: bool,
) -> &'static str {
    match state {
        SessionRuntimeState::Connecting => "Connecting",
        SessionRuntimeState::Disconnected => "Disconnected",
        SessionRuntimeState::ReadClosed => "Peer closed output",
        SessionRuntimeState::Online if !real => "Simulated",
        SessionRuntimeState::Online if local => "Running",
        SessionRuntimeState::Online => "Connected",
    }
}
