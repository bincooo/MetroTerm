use super::*;

impl Workbench {
    pub(in crate::shell) fn render_footer_sender_panel(
        &self,
        width_px: f32,
        height_px: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_dock_zone_stack(DockZone::Footer, width_px, height_px, true, cx)
    }
}

impl Workbench {
    pub(in crate::shell) fn render_sender_view_body(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;
        let is_editor_focused = self.active_input == ActiveTextInput::SenderEditor;

        // Split by '\n' so pressing Enter immediately creates a new numbered line;
        // when empty (`""`), keeps 1 blank user-input row with ZERO pre-filled content.
        let raw_lines: Vec<String> = self
            .sender
            .buffer
            .split('\n')
            .map(ToOwned::to_owned)
            .collect();
        let clamped_cur = self.sender_cursor.min(self.sender.buffer.len());
        let cursor_line_idx = self.sender.buffer[..clamped_cur]
            .bytes()
            .filter(|&b| b == b'\n')
            .count();

        let is_line = self.sender.granularity == SendGranularity::Line;
        let (interval_val, interval_unit) = self.sender.interval_value_and_unit();
        let rep_at_min = self.sender.is_repeat_at_min();
        let rep_at_max = self.sender.is_repeat_at_max();
        let int_at_min = self.sender.is_interval_at_min();
        let int_at_max = self.sender.is_interval_at_max();
        let mono_family = self.mono_font_family.clone();
        let show_target_picker = self.sender.target_mode == SenderTargetMode::Select;

        div()
            .flex_1()
            .w_full()
            .bg(to_hsla(ui.sender_bg))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                // Sender Controls Bar: [▶][■] | 按: [✓]行 [ ]字符  次数: [ 1 ▴▾ ]  间隔: [ 1.00 s ▴▾ ]  目标: [ 当前会话 ▾ ]
                div()
                    .min_h(px(34.0))
                    .w_full()
                    .px(px(8.0))
                    .py(px(4.0))
                    .bg(to_hsla(ui.sender_bg))
                    .border_b_1()
                    .border_color(to_hsla(ui.line_soft))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .line_height(px(24.0))
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(
                                create_icon_button(
                                    "sender-play",
                                    IconName::Play,
                                    15.0,
                                    26.0,
                                    24.0,
                                    to_hsla(ui.sender_play),
                                    to_hsla(ui.hover),
                                    tr("Send now (Ctrl+Enter)"),
                                    ui,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.dispatch_sender(cx);
                                    },
                                )),
                            )
                            .child(
                                // Split branches: `create_icon_button` already sets a hover
                                // style, so the idle variant must not layer another one
                                // (GPUI debug-asserts a second hover on the same element).
                                if self.sender.is_running {
                                    create_icon_button(
                                        "sender-stop",
                                        IconName::Stop,
                                        14.0,
                                        26.0,
                                        24.0,
                                        to_hsla(ui.sender_stop),
                                        to_hsla(ui.hover),
                                        tr("Stop sending"),
                                        ui,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sender.stop_run();
                                        this.status_message =
                                            tr("Sender stopped; remaining input was cancelled.")
                                                .to_owned();
                                        cx.notify();
                                    }))
                                    .into_any_element()
                                } else {
                                    with_metro_tooltip(
                                        div()
                                            .id("sender-stop-idle")
                                            .w(px(26.0))
                                            .h(px(24.0))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_default()
                                            .hover(|s| s.bg(gpui::transparent_black()))
                                            .child(create_icon(
                                                IconName::Stop,
                                                14.0,
                                                to_hsla(ui.faint),
                                            )),
                                        tr("Stop sending"),
                                        ui,
                                    )
                                    .into_any_element()
                                },
                            ),
                    )
                    .child(div().w(px(1.0)).h(px(16.0)).bg(to_hsla(ui.line)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(m.ui_font_size))
                                    .text_color(to_hsla(ui.muted))
                                    .h(px(24.0))
                                    .line_height(px(24.0))
                                    .child(tr("By:")),
                            )
                            .child(with_metro_tooltip(
                                create_radio("sender-gran-line", is_line, tr("Line"), ui).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.commit_number_edit(cx);
                                        this.sender.granularity = SendGranularity::Line;
                                        cx.notify();
                                    }),
                                ),
                                tr("Send by line (append Enter)"),
                                ui,
                            ))
                            .child(with_metro_tooltip(
                                create_radio("sender-gran-char", !is_line, tr("Char"), ui)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.commit_number_edit(cx);
                                        this.sender.granularity = SendGranularity::Char;
                                        cx.notify();
                                    })),
                                tr("Send character by character"),
                                ui,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .text_size(px(m.ui_font_size))
                                    .text_color(to_hsla(ui.muted))
                                    .h(px(24.0))
                                    .line_height(px(24.0))
                                    .child(tr("Count:")),
                            )
                            .child(self.render_metro_number_input(
                                "sender-count",
                                66.0,
                                24.0,
                                self.sender.repeat_count.to_string(),
                                None,
                                rep_at_min,
                                rep_at_max,
                                self.active_input == ActiveTextInput::NumberField("sender-count"),
                                ui,
                                |this, delta, cx| {
                                    this.sender.step_repeat(delta);
                                    cx.notify();
                                },
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .text_size(px(m.ui_font_size))
                                    .text_color(to_hsla(ui.muted))
                                    .h(px(24.0))
                                    .line_height(px(24.0))
                                    .child(tr("Interval:")),
                            )
                            .child(self.render_metro_number_input(
                                "sender-interval",
                                86.0,
                                24.0,
                                interval_val,
                                Some(interval_unit),
                                int_at_min,
                                int_at_max,
                                self.active_input
                                    == ActiveTextInput::NumberField("sender-interval"),
                                ui,
                                |this, delta, cx| {
                                    this.sender.step_interval(delta);
                                    cx.notify();
                                },
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .text_size(px(m.ui_font_size))
                                    .text_color(to_hsla(ui.muted))
                                    .h(px(24.0))
                                    .line_height(px(24.0))
                                    .child(tr("Target:")),
                            )
                            .child({
                                let target_open =
                                    self.active_popover == Some(FloatingPopover::SenderTarget);
                                let bounds_probe = self.sender_target_bounds.clone();
                                // Outer unpadded/borderless probe box guarantees `bounds` equals the exact
                                // outer border-box `(x, y, 148, 24)` of `sender-target-select` (`0px` inset).
                                div()
                                    .relative()
                                    .w(px(148.0))
                                    .h(px(24.0))
                                    .child(
                                        canvas(
                                            move |bounds, _window, _cx| {
                                                bounds_probe.set(Some(bounds));
                                            },
                                            |_bounds, (), _window, _cx| {},
                                        )
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .size_full(),
                                    )
                                    .child(
                                        create_select_trigger(
                                            "sender-target-select",
                                            ui,
                                            target_open,
                                        )
                                        .size_full()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_popover(FloatingPopover::SenderTarget);
                                            this.show_workbench_popup(
                                                FloatingPopover::SenderTarget,
                                                window,
                                                cx,
                                            );
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .h_full()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .line_height(px(22.0))
                                                .text_size(px(m.ui_font_size))
                                                .text_color(to_hsla(ui.ink))
                                                .child(tr(self.sender.target_mode.label())),
                                        )
                                        .child(
                                            create_select_indicator(
                                                if target_open {
                                                    IconName::ChevronUp
                                                } else {
                                                    IconName::ChevronDown
                                                },
                                                13.0,
                                                to_hsla(if target_open {
                                                    ui.ink
                                                } else {
                                                    ui.muted
                                                }),
                                            ),
                                        ),
                                    )
                            }),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .h_full()
                            .overflow_hidden()
                            .child(
                                div()
                                    .id("sender-editor-box")
                                    .on_drop(cx.listener(
                                        |this, paths: &gpui::ExternalPaths, window, cx| {
                                            cx.stop_propagation();
                                            this.insert_sender_paths(paths, window, cx);
                                        },
                                    ))
                                    .relative()
                                    .when(is_editor_focused, |el| {
                                        el.child(ime::anchor(
                                            cx.entity(),
                                            self.focus_handle.clone(),
                                        ))
                                    })
                                    .size_full()
                                    .overflow_y_scroll()
                                    .restrict_scroll_to_axis()
                                    .track_scroll(&self.scroll_sender)
                                    .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| {
                                        cx.notify();
                                    }))
                                    .bg(to_hsla(ui.sender_bg))
                                    .cursor_text()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        window.focus(&this.focus_handle, cx);
                                        this.commit_number_edit(cx);
                                        this.active_input = ActiveTextInput::SenderEditor;
                                        this.edit_field = ActiveTextInput::None;
                                        this.sender_cursor = this.sender.buffer.len();
                                        this.input_caret_on = true;
                                        cx.notify();
                                    }))
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(5.0))
                                            .flex_shrink_0()
                                            .flex()
                                            .flex_row()
                                            .child(
                                                div()
                                                    .w(px(36.0))
                                                    .h_full()
                                                    .bg(to_hsla(ui.sender_bg))
                                                    .border_r_1()
                                                    .border_color(to_hsla(ui.line_soft)),
                                            )
                                            .child(div().flex_1().h_full()),
                                    )
                                    .children(raw_lines.into_iter().enumerate().map(
                                        |(idx, line)| {
                                            let is_cur_line =
                                                is_editor_focused && idx == cursor_line_idx;
                                            let line_start = self
                                                .sender
                                                .buffer
                                                .split('\n')
                                                .take(idx)
                                                .map(|s| s.len() + 1)
                                                .sum::<usize>();
                                            let mono_g = mono_family.clone();
                                            let mono_t = mono_family.clone();

                                            div()
                                                .w_full()
                                                .h(px(20.0))
                                                .flex_shrink_0()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .child(
                                                    div()
                                                        .w(px(36.0))
                                                        .h_full()
                                                        .px(px(7.0))
                                                        .bg(to_hsla(ui.sender_bg))
                                                        .border_r_1()
                                                        .border_color(to_hsla(ui.line_soft))
                                                        .flex()
                                                        .items_center()
                                                        .justify_end()
                                                        .font_family(mono_g)
                                                        .text_size(px(m.ui_font_size))
                                                        .line_height(px(20.0))
                                                        .text_color(if is_cur_line {
                                                            to_hsla(ui.ink)
                                                        } else {
                                                            to_hsla(ui.gutter_ink)
                                                        })
                                                        .child((idx + 1).to_string()),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .h_full()
                                                        .px(px(8.0))
                                                        .flex()
                                                        .items_center()
                                                        .font_family(mono_t)
                                                        .text_size(px(m.ui_font_size))
                                                        .line_height(px(20.0))
                                                        .text_color(to_hsla(ui.ink))
                                                        .child(self.interactive_edit_value(
                                                            ActiveTextInput::SenderEditor,
                                                            line.clone(),
                                                            line_start,
                                                            self.edit_sender_line(
                                                                &line,
                                                                line_start,
                                                                is_cur_line,
                                                            ),
                                                            cx.entity(),
                                                            self.focus_handle.clone(),
                                                        )),
                                                )
                                        },
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .w_full()
                                            .min_h(px(5.0))
                                            .flex()
                                            .flex_row()
                                            .child(
                                                div()
                                                    .w(px(36.0))
                                                    .h_full()
                                                    .bg(to_hsla(ui.sender_bg))
                                                    .border_r_1()
                                                    .border_color(to_hsla(ui.line_soft)),
                                            )
                                            .child(div().flex_1().h_full()),
                                    ),
                            )
                            .child(self.render_metro_v_scrollbar(
                                ScrollbarId::Sender,
                                0.0,
                                0.0,
                                cx,
                            )),
                    )
                    .when(show_target_picker, |el| {
                        el.child(
                            div()
                                .w(px(210.0))
                                .h_full()
                                .border_l_1()
                                .border_color(to_hsla(ui.line_soft))
                                .bg(to_hsla(ui.panel))
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .h(px(24.0))
                                        .px(px(10.0))
                                        .border_b_1()
                                        .border_color(to_hsla(ui.line_soft))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .text_size(px(m.ui_font_size))
                                        .text_color(to_hsla(ui.muted))
                                        .child(tr("Select session"))
                                        .child(format!(
                                            "{}/{}",
                                            self.sender.selected_tab_ids.len(),
                                            self.tabs.len()
                                        )),
                                )
                                .children(self.tabs.iter().enumerate().map(|(i, t)| {
                                    let tid = t.id.clone();
                                    let checked = self.sender.selected_tab_ids.contains(&tid);
                                    create_checkbox(("sender-pick-tab", i), checked, "", ui)
                                        .px(px(10.0))
                                        .h(px(24.0))
                                        .child(
                                            div()
                                                .text_size(px(m.ui_font_size))
                                                .text_color(to_hsla(ui.ink))
                                                .child(t.title.clone()),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(pos) = this
                                                .sender
                                                .selected_tab_ids
                                                .iter()
                                                .position(|x| x == &tid)
                                            {
                                                this.sender.selected_tab_ids.remove(pos);
                                            } else {
                                                this.sender.selected_tab_ids.push(tid.clone());
                                            }
                                            cx.notify();
                                        }))
                                })),
                        )
                    }),
            )
    }
}
