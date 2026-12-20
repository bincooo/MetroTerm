use super::*;
use crate::shell::agent::{agent_state_indicator, session_agent_state_label};

impl Workbench {
    pub(in crate::shell) fn render_sessions_view_body(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;
        let q = self.explorer_filter.trim().to_lowercase();
        let filtered_tabs: Vec<(usize, &TerminalTabEntry)> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                q.is_empty()
                    || t.title.to_lowercase().contains(&q)
                    || t.profile.host.to_lowercase().contains(&q)
            })
            .collect();

        div()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(self.render_panel_filter_bar("筛选打开的标签页", false, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("open-sessions-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .restrict_scroll_to_axis()
                            .track_scroll(&self.scroll_sessions)
                            .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| cx.notify()))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .h(px(24.0))
                                    .px(px(10.0))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .text_size(px(m.ui_font_size))
                                    .text_color(to_hsla(ui.muted))
                                    .child(if self.language == Language::English {
                                        format!("{} open tabs", filtered_tabs.len())
                                    } else {
                                        format!("{} 个打开的标签页", filtered_tabs.len())
                                    }),
                            )
                            .children(filtered_tabs.into_iter().map(|(idx, tab)| {
                                let is_active = idx == self.active_tab_idx;
                                let (icon_kind, icon_color) = match tab.profile.transport {
                                    TransportKind::Local => (IconName::Terminal, ui.icon_session),
                                    TransportKind::Ssh
                                    | TransportKind::Telnet
                                    | TransportKind::RawTcp => {
                                        (IconName::Server, ui.icon_terminal_tab)
                                    }
                                    TransportKind::Serial => (
                                        IconName::Serial,
                                        if self.theme.mode == MetroThemeMode::Light {
                                            ui.icon_session
                                        } else {
                                            ColorRgba::rgb(0x56adbc)
                                        },
                                    ),
                                };
                                let agent = tab.primary_view.read(cx).session.agent_status();
                                let endpoint = tab.profile.endpoint_summary();
                                let summary = if tab.profile.transport == TransportKind::Local {
                                    format!("{} · {endpoint}", tr("Local"))
                                } else {
                                    endpoint
                                };

                                let mut tip = vec![
                                    (tr("Name").into(), tab.title.clone()),
                                    (
                                        tr("Type").into(),
                                        if tab.profile.transport == TransportKind::Local {
                                            tr("Local")
                                        } else {
                                            tab.profile.transport.badge()
                                        }
                                        .into(),
                                    ),
                                    (
                                        tr(if tab.profile.transport == TransportKind::Local {
                                            "Shell"
                                        } else {
                                            "Address"
                                        })
                                        .into(),
                                        summary.clone(),
                                    ),
                                    (
                                        tr("Status").into(),
                                        tr(session_status_label(
                                            tab.primary_view.read(cx).session.runtime_state(),
                                            tab.profile.transport == TransportKind::Local,
                                            self.spawn_real_pty,
                                        ))
                                        .into(),
                                    ),
                                ];
                                let folders =
                                    self.explorer.folder_chain(tab.profile.folder_id.as_deref());
                                if !folders.is_empty() {
                                    tip.push((tr("Folder").into(), folders.join(" / ")));
                                }
                                let drag = TerminalTabDrag {
                                    id: tab.id.clone(),
                                    workspace: self.current_window,
                                    label: tab.title.clone(),
                                    icon: icon_kind,
                                    ui: *ui,
                                    cursor_offset: point(px(0.0), px(0.0)),
                                };
                                let drop_id = tab.id.clone();
                                let row_id_ctx = tab.id.clone();
                                let highlight_id = drop_id.clone();
                                let drag_workspace = self.current_window;
                                let drag_line = to_hsla(ui.control_focus);
                                with_metro_table_tooltip(
                                    div()
                                        .id(("open-sess-row", idx))
                                        .drag_over::<TerminalTabDrag>(move |style, drag, _, _| {
                                            if drag.workspace == drag_workspace
                                                && drag.id != highlight_id
                                            {
                                                style.border_t_2().border_color(drag_line)
                                            } else {
                                                style
                                            }
                                        })
                                        .on_drag(drag, |info: &TerminalTabDrag, offset, _, cx| {
                                            let mut preview = info.clone();
                                            preview.cursor_offset = offset;
                                            cx.new(|_| preview)
                                        })
                                        .on_drop(cx.listener(
                                            move |this, drag: &TerminalTabDrag, _, cx| {
                                                cx.stop_propagation();
                                                this.reorder_session_list_tab(drag, &drop_id, cx);
                                            },
                                        ))
                                        .h(px(if agent.is_some() { 52.0 } else { 28.0 }))
                                        .px(px(10.0))
                                        .flex_shrink_0()
                                        .bg(if is_active {
                                            to_hsla(ui.tree_row_active_bg)
                                        } else {
                                            gpui::transparent_black()
                                        })
                                        .hover(|s| s.bg(to_hsla(ui.hover)))
                                        .cursor_pointer()
                                        .flex()
                                        .flex_col()
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(
                                                move |this, ev: &MouseDownEvent, window, cx| {
                                                    cx.stop_propagation();
                                                    dismiss_metro_tooltips(cx);
                                                    this.close_popovers();
                                                    let row_id = row_id_ctx.clone();
                                                    this.terminal_context_target = Some(row_id.clone());
                                                    this.session_list_context_target = Some(row_id);
                                                    this.session_list_context_pos = (
                                                        ev.position.x / px(1.0),
                                                        ev.position.y / px(1.0),
                                                    );
                                                    this.active_popover =
                                                        Some(FloatingPopover::SessionListContext);
                                                    this.bump_menu_anim();
                                                    this.show_workbench_popup(
                                                        FloatingPopover::SessionListContext,
                                                        window,
                                                        cx,
                                                    );
                                                    this.active_input = ActiveTextInput::None;
                                                    cx.notify();
                                                },
                                            ),
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.activate_terminal_tab(idx);
                                            this.active_input = ActiveTextInput::None;
                                            if let Some(t) = this.tabs.get(idx) {
                                                let fh =
                                                    t.primary_view.read(cx).focus_handle.clone();
                                                window.focus(&fh, cx);
                                            }
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .h(px(28.0))
                                                .w_full()
                                                .flex_shrink_0()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(7.0))
                                                        .overflow_hidden()
                                                        .child(create_icon(
                                                            icon_kind,
                                                            15.0,
                                                            to_hsla(icon_color),
                                                        ))
                                                        .child(
                                                            div()
                                                                .min_w_0()
                                                                .overflow_hidden()
                                                                .whitespace_nowrap()
                                                                .text_size(px(m.ui_font_size))
                                                                .text_color(if is_active {
                                                                    to_hsla(ui.tree_row_active_ink)
                                                                } else {
                                                                    to_hsla(ui.row_ink)
                                                                })
                                                                .child(tab.title.clone()),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .max_w(px(135.0))
                                                        .min_w_0()
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_size(px(m.ui_font_size))
                                                        .text_color(to_hsla(ui.muted))
                                                        .child(summary),
                                                )
                                                .child(
                                                    div().flex_shrink_0().w(px(6.0)).h(px(6.0)).bg(
                                                        to_hsla(
                                                            if tab
                                                                .primary_view
                                                                .read(cx)
                                                                .session
                                                                .is_alive()
                                                            {
                                                                ui.accent_online
                                                            } else {
                                                                ui.muted
                                                            },
                                                        ),
                                                    ),
                                                ),
                                        )
                                        .when_some(agent, |el, agent| {
                                            el.child(
                                                div()
                                                    .id(("open-sess-agent", idx))
                                                    .h(px(24.0))
                                                    .w_full()
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(7.0))
                                                    .child(agent_state_indicator(
                                                        idx,
                                                        agent.state,
                                                        ui,
                                                    ))
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .overflow_hidden()
                                                            .whitespace_nowrap()
                                                            .text_size(px(m.ui_font_size))
                                                            .text_color(to_hsla(ui.muted))
                                                            .child(agent.name),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .text_size(px(m.ui_font_size))
                                                            .text_color(to_hsla(ui.muted))
                                                            .child(session_agent_state_label(
                                                                agent.state,
                                                            )),
                                                    ),
                                            )
                                        }),
                                    tip,
                                    ui,
                                )
                            })),
                    )
                    .child(self.render_metro_v_scrollbar(ScrollbarId::Sessions, 0.0, 0.0, cx)),
            )
    }

    pub(in crate::shell) fn render_snippets_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;
        let accent = self.active_accent();
        let active_profile_id = self.tabs.get(self.active_tab_idx).map(|tab| tab.profile.id.as_str()).unwrap_or_default();
        let visible_snippets = self.snippets.iter().filter(|snippet| snippet.profile_id == active_profile_id).collect::<Vec<_>>();
        div()
            .relative()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .child(
                div()
                    .id("snippets-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.scroll_snippets)
                    .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| cx.notify()))
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .children(visible_snippets.into_iter().enumerate().map(|(i, snip)| {
                        let cmd = snip.command.clone();
                        let title = snip.title.clone();
                        let cat = snip.category.clone();
                        with_metro_tooltip(
                            div()
                                .id(("snip-card", i))
                                .p(px(8.0))
                                .bg(to_hsla(ui.control_bg))
                                .border_1()
                                .border_color(to_hsla(ui.line))
                                .hover(move |s| s.border_color(to_hsla(accent)))
                                .cursor_pointer()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(tab) = this.tabs.get(this.active_tab_idx) {
                                        tab.primary_view
                                            .read(cx)
                                            .session
                                            .send_raw(format!("{cmd}\r").into_bytes());
                                        this.status_message = format!("已运行片段: {title}");
                                        cx.notify();
                                    }
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .justify_between()
                                        .text_size(px(m.ui_font_size))
                                        .child(
                                            div()
                                                .text_color(to_hsla(ui.ink))
                                                .child(snip.title.clone()),
                                        )
                                        .child(div().text_color(to_hsla(accent)).child(cat)),
                                )
                                .child(
                                    div()
                                        .text_size(px(m.ui_font_size))
                                        .text_color(to_hsla(ui.muted))
                                        .child(snip.command.clone()),
                                ),
                            tr("Click to send this snippet to the current terminal"),
                            ui,
                        )
                    })),
            )
            .child(self.render_metro_v_scrollbar(ScrollbarId::Snippets, 0.0, 0.0, cx))
    }
}
