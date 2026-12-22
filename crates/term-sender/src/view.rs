//! GPUI rendering for the Sender panel entity.
use crate::{ActiveField, NumberField, Panel, SendGranularity, SenderTargetMode, StepperHoverPart};
use gpui::AnimationExt as _;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, Entity, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Render, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, canvas,
    div, px, size,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;
use term_i18n::i18n;
use term_theme::{MetroMetrics, UiTokens};
use term_ui::{
    IconName, TextViewport, create_checkbox, create_icon, create_icon_button, create_ime_anchor,
    create_number_field, create_number_step, create_number_stepper, create_number_value_area,
    create_positioned_select_menu, create_radio, create_scrollbar_geometry,
    create_scrolling_text_hitbox, create_select_indicator, create_select_option,
    create_select_scroll_area, create_select_trigger, create_select_value,
    number_stepper_arrow_color, number_stepper_colors, render_form_text, render_number_value,
    to_hsla, with_metro_tooltip,
};

impl Panel {
    #[allow(clippy::too_many_arguments)]
    fn render_number_input(
        &self,
        field: NumberField,
        width: f32,
        height: f32,
        unit_suffix: Option<&'static str>,
        at_min: bool,
        at_max: bool,
        ui: &UiTokens,
        _m: &MetroMetrics,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let focused = self.active_field == ActiveField::Number(field);
        let value_text = self.number_value_text(field);
        let (value_before, value_after, value_selected) =
            self.number_display_parts(field, value_text, focused);
        let hover_part = self
            .hovered_stepper
            .and_then(|(hovered, part)| (hovered == field).then_some(part));
        let box_hovered = hover_part.is_some();
        let up_hovered = hover_part == Some(StepperHoverPart::Up) && !at_max;
        let dn_hovered = hover_part == Some(StepperHoverPart::Down) && !at_min;
        let dark = self.host.theme(&*cx).mode == term_theme::MetroThemeMode::Dark;
        let colors = number_stepper_colors(ui, dark, focused, box_hovered);
        let line_col = colors.line;
        let focus_col = colors.focus;
        let bg_col = colors.background;
        let hover_bg = colors.hover_background;
        let btn_hover_bg = colors.button_hover_background;
        let text_col = colors.text;
        let up_col = to_hsla(number_stepper_arrow_color(
            ui,
            dark,
            at_max,
            focused,
            box_hovered,
            up_hovered,
        ));
        let dn_col = to_hsla(number_stepper_arrow_color(
            ui,
            dark,
            at_min,
            focused,
            box_hovered,
            dn_hovered,
        ));
        let id_base = field.id();
        let focus = self.focus_handle.clone();
        let entity = cx.entity();
        let viewport = self
            .text_viewports
            .borrow_mut()
            .entry(id_base)
            .or_default()
            .clone();
        let cursor = if focused {
            self.number_draft.as_ref().map(|draft| draft.cursor)
        } else {
            None
        };
        let down_entity = entity.clone();
        let drag_entity = entity.clone();
        let up_entity = entity.clone();
        let focus_down = focus.clone();
        let value_area = create_number_value_area()
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .text_size(term_ui::ui_text_size(12.0))
                    .child(create_scrolling_text_hitbox(
                        SharedString::from(format!("sender-number-{id_base}")),
                        format!("{value_before}{value_after}"),
                        render_number_value(
                            value_before,
                            value_after,
                            value_selected,
                            focused && self.caret_on,
                            text_col,
                            to_hsla(ui.caret),
                            to_hsla(ui.control_focus),
                        ),
                        true,
                        viewport,
                        cursor,
                        move |pos, ev, window, app| {
                            window.focus(&focus_down, app);
                            down_entity.update(app, |panel, cx| {
                                let previous = panel.active_field == ActiveField::Number(field);
                                panel.start_number_edit(field, cx);
                                if let Some(draft) = panel.number_draft.as_mut() {
                                    let cursor = pos.min(draft.text.len());
                                    if !ev.modifiers.shift || !previous {
                                        draft.anchor = cursor;
                                    }
                                    draft.cursor = cursor;
                                    if ev.click_count >= 2 {
                                        draft.anchor = 0;
                                        draft.cursor = draft.text.len();
                                    }
                                }
                                panel.active_field = ActiveField::Number(field);
                                panel.ime_marked = None;
                                panel.edit_dragging = ev.click_count < 2;
                                panel.caret_on = true;
                                cx.notify();
                            });
                        },
                        move |pos, app| {
                            drag_entity.update(app, |panel, cx| {
                                if panel.edit_dragging
                                    && panel.active_field == ActiveField::Number(field)
                                {
                                    if let Some(draft) = panel.number_draft.as_mut() {
                                        draft.cursor = pos.min(draft.text.len());
                                    }
                                    cx.notify();
                                }
                            });
                        },
                        move |app| {
                            up_entity.update(app, |panel, _| panel.edit_dragging = false);
                        },
                    )),
            )
            .when_some(unit_suffix, |el, unit| {
                el.child(
                    div()
                        .text_size(term_ui::ui_text_size(11.0))
                        .text_color(to_hsla(ui.muted))
                        .child(unit),
                )
            });

        let field_for_step = field;
        create_number_field(
            SharedString::from(format!("{id_base}-box")),
            width,
            height,
            bg_col,
            line_col,
            focus_col,
            hover_bg,
        )
        .relative()
        .child({
            let probe = match field {
                NumberField::Count => self.state.number_bounds[0].clone(),
                NumberField::Interval => self.state.number_bounds[1].clone(),
            };
            canvas(
                move |bounds, _, _| {
                    bounds_probe(probe.clone(), bounds);
                },
                |_, (), _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        })
        .border_color(if focused || box_hovered {
            focus_col
        } else {
            line_col
        })
        .on_hover(cx.listener(move |panel, hovered: &bool, _, cx| {
            if *hovered {
                if panel.hovered_stepper.map(|(f, _)| f) != Some(field) {
                    panel.hovered_stepper = Some((field, StepperHoverPart::Box));
                    cx.notify();
                }
            } else if panel.hovered_stepper.map(|(f, _)| f) == Some(field) {
                panel.hovered_stepper = None;
                cx.notify();
            }
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |panel, _: &MouseDownEvent, window, cx| {
                window.focus(&panel.focus_handle, cx);
                panel.start_number_edit(field, cx);
                cx.stop_propagation();
                cx.notify();
            }),
        )
        .on_scroll(cx.listener(move |panel, ev: &ScrollEvent, window, cx| {
            if panel.active_field != ActiveField::Number(field)
                || !panel.focus_handle.is_focused(window)
                || !window.is_window_active()
            {
                return;
            }
            let raw = match ev.delta {
                gpui::ScrollDelta::Lines(pt) => pt.y,
                gpui::ScrollDelta::Pixels(pt) => pt.y / px(16.0),
            };
            if raw.abs() < 0.05 {
                return;
            }
            let mult = if ev.modifiers.shift { 10 } else { 1 };
            panel.commit_number_edit(cx);
            if raw > 0.0 && !at_max {
                panel.step_number(field_for_step, mult, cx);
            } else if raw < 0.0 && !at_min {
                panel.step_number(field_for_step, -mult, cx);
            }
            panel.start_number_edit(field, cx);
            cx.stop_propagation();
        }))
        .flex()
        .items_center()
        .child(value_area)
        .child(
            create_number_stepper(
                if dark { 16.0 } else { 18.0 },
                line_col,
                if dark {
                    gpui::transparent_black()
                } else {
                    to_hsla(ui.control_hover)
                },
            )
            .child(with_metro_tooltip(
                create_number_step(SharedString::from(format!("{id_base}-up")))
                    .bg(if up_hovered {
                        btn_hover_bg
                    } else {
                        gpui::transparent_black()
                    })
                    .when(!at_max, |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.bg(btn_hover_bg))
                            .on_hover(cx.listener(move |panel, hovered: &bool, _, cx| {
                                if *hovered {
                                    panel.hovered_stepper = Some((field, StepperHoverPart::Up));
                                    cx.notify();
                                } else if panel.hovered_stepper
                                    == Some((field, StepperHoverPart::Up))
                                {
                                    panel.hovered_stepper = Some((field, StepperHoverPart::Box));
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(
                                move |panel, ev: &gpui::ClickEvent, window, cx| {
                                    window.focus(&panel.focus_handle, cx);
                                    panel.commit_number_edit(cx);
                                    let mult = if ev.modifiers().shift { 10 } else { 1 };
                                    panel.step_number(field, mult, cx);
                                    panel.start_number_edit(field, cx);
                                },
                            ))
                    })
                    .when(at_max, |el| el.cursor_default())
                    .child(create_icon(IconName::StepperUp, 9.0, up_col)),
                i18n("Increase (hold Shift ×10)"),
                ui,
            ))
            .child(div().w_full().h(px(1.0)).bg(line_col))
            .child(with_metro_tooltip(
                create_number_step(SharedString::from(format!("{id_base}-dn")))
                    .bg(if dn_hovered {
                        btn_hover_bg
                    } else {
                        gpui::transparent_black()
                    })
                    .when(!at_min, |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.bg(btn_hover_bg))
                            .on_hover(cx.listener(move |panel, hovered: &bool, _, cx| {
                                if *hovered {
                                    panel.hovered_stepper = Some((field, StepperHoverPart::Down));
                                    cx.notify();
                                } else if panel.hovered_stepper
                                    == Some((field, StepperHoverPart::Down))
                                {
                                    panel.hovered_stepper = Some((field, StepperHoverPart::Box));
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(
                                move |panel, ev: &gpui::ClickEvent, window, cx| {
                                    window.focus(&panel.focus_handle, cx);
                                    panel.commit_number_edit(cx);
                                    let mult = if ev.modifiers().shift { 10 } else { 1 };
                                    panel.step_number(field, -mult, cx);
                                    panel.start_number_edit(field, cx);
                                },
                            ))
                    })
                    .when(at_min, |el| el.cursor_default())
                    .child(create_icon(IconName::StepperDown, 9.0, dn_col)),
                i18n("Decrease (hold Shift ×10)"),
                ui,
            )),
        )
    }

    pub(crate) fn step_number(&mut self, field: NumberField, delta: i32, cx: &mut Context<Self>) {
        match field {
            NumberField::Count => self.state.step_repeat(delta),
            NumberField::Interval => self.state.step_interval(delta),
        }
        cx.notify();
    }

    fn editor_line_content(
        &self,
        line: &str,
        start: usize,
        is_cursor_line: bool,
        ui: &UiTokens,
    ) -> gpui::Div {
        let (anchor, cursor) = self.editor_selection(&self.state.buffer);
        let lo = anchor.min(cursor);
        let hi = anchor.max(cursor);
        let end = start + line.len();
        let selection =
            (self.active_field == ActiveField::Editor && lo < hi && lo < end && hi > start)
                .then_some((
                    lo.saturating_sub(start).min(line.len()),
                    hi.saturating_sub(start).min(line.len()),
                ));
        let at = cursor.saturating_sub(start).min(line.len());
        render_form_text(
            line.to_string(),
            at,
            selection,
            is_cursor_line && lo == hi && self.caret_on,
            to_hsla(ui.ink),
            to_hsla(ui.caret),
            to_hsla(ui.control_focus),
        )
    }

    fn render_scrollbar(&self, ui: &UiTokens, cx: &mut Context<Self>) -> AnyElement {
        let handle_paint = self.scroll_handle.clone();
        let handle_click = self.scroll_handle.clone();
        let has_overflow = self.scroll_handle.max_offset().y > px(1.0);
        let weak_self = cx.entity().downgrade();
        let track_bounds = Rc::new(Cell::new(None::<gpui::Bounds<gpui::Pixels>>));
        let track_prepaint = track_bounds.clone();
        let track_click = track_bounds.clone();
        let thumb_col = to_hsla(ui.sb_thumb);
        div()
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .w(px(10.0))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, move |ev, _, _| {
                if let Some(bounds) = track_click.get() {
                    let max = handle_click.max_offset().y / px(1.0);
                    if max > 1.0 {
                        let rel = ((ev.position.y - bounds.origin.y) / bounds.size.height)
                            .clamp(0.0, 1.0);
                        let cur = handle_click.offset();
                        handle_click.set_offset(gpui::point(cur.x, px(-rel * max)));
                    }
                }
            })
            .child(
                canvas(
                    move |bounds, window, _cx| {
                        track_prepaint.set(Some(bounds));
                        let now_overflow = handle_paint.max_offset().y > px(1.0);
                        if now_overflow != has_overflow {
                            let weak = weak_self.clone();
                            window.on_next_frame(move |_, app| {
                                let _ = weak.update(app, |_, cx| cx.notify());
                            });
                        }
                        (
                            handle_paint.offset().y / px(1.0),
                            handle_paint.max_offset().y / px(1.0),
                        )
                    },
                    move |bounds: gpui::Bounds<gpui::Pixels>,
                          (off_y, max_y): (f32, f32),
                          window: &mut gpui::Window,
                          _cx| {
                        if max_y <= 1.0 {
                            return;
                        }
                        let geometry =
                            create_scrollbar_geometry(bounds.size.height / px(1.0), max_y, off_y);
                        window.paint_quad(gpui::fill(
                            gpui::Bounds::new(
                                gpui::point(
                                    bounds.origin.x + px(2.0),
                                    bounds.origin.y + px(geometry.thumb_start),
                                ),
                                size(px(6.0), px(geometry.thumb_size)),
                            ),
                            thumb_col,
                        ));
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }

    /// Build the in-window target dropdown menu for the app's popover layer.
    #[allow(clippy::too_many_arguments)]
    pub fn render_target_menu(
        &self,
        ui: &UiTokens,
        left: f32,
        top: f32,
        width: f32,
        actual_h: f32,
        menu_h: f32,
        anim_seq: u64,
        slide_dir: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows: Vec<AnyElement> = SenderTargetMode::ALL
            .into_iter()
            .enumerate()
            .map(|(i, mode)| {
                create_select_option(("pop-st-mode", i), ui, self.state.target_mode == mode)
                    .on_click(cx.listener(move |panel, _, _, cx| {
                        panel.state.target_mode = mode;
                        panel.host.close_popovers(&mut *cx);
                        cx.notify();
                    }))
                    .child(create_select_value(i18n(mode.label())))
                    .into_any_element()
            })
            .collect();
        create_positioned_select_menu("popover-sender-target", ui, left, top, width, actual_h)
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(create_select_scroll_area(
                "sender-select-list",
                rows,
                &self.state.select_scroll,
                ui,
                menu_h > actual_h + 0.5,
            ))
            .with_animation(
                ("pop-st-anim", anim_seq),
                gpui::Animation::new(Duration::from_millis(135))
                    .with_easing(|t| 1.0 - (1.0 - t).powi(4)),
                move |el, delta| {
                    el.opacity(0.18 + 0.82 * delta)
                        .top(px(top + slide_dir * (1.0 - delta)))
                },
            )
            .into_any_element()
    }

    /// Current target mode, for the app's native popup shell.
    #[must_use]
    pub fn target_mode(&self) -> SenderTargetMode {
        self.state.target_mode
    }

    /// Target dropdown options for the native popup shell.
    #[must_use]
    pub fn target_options(&self) -> Vec<(SenderTargetMode, bool, &'static str)> {
        SenderTargetMode::ALL
            .into_iter()
            .map(|mode| (mode, self.state.target_mode == mode, mode.label()))
            .collect()
    }
}

fn bounds_probe(
    probe: Rc<Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    bounds: gpui::Bounds<gpui::Pixels>,
) -> gpui::Bounds<gpui::Pixels> {
    probe.set(Some(bounds));
    bounds
}

impl Render for Panel {
    fn render(&mut self, _window: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.host.theme(&*cx);
        let ui = &theme.ui;
        let m = &theme.metrics;
        let mono_family = self.host.mono_font_family(&*cx);
        let is_editor_focused = self.active_field == ActiveField::Editor;
        let raw_lines: Vec<String> = self
            .state
            .buffer
            .split('\n')
            .map(ToOwned::to_owned)
            .collect();
        let clamped_cur = self.state.cursor.min(self.state.buffer.len());
        let cursor_line_idx = self.state.buffer[..clamped_cur]
            .bytes()
            .filter(|&b| b == b'\n')
            .count();
        let is_line = self.state.granularity == SendGranularity::Line;
        let (_, interval_unit) = self.state.interval_value_and_unit();
        let rep_at_min = self.state.is_repeat_at_min();
        let rep_at_max = self.state.is_repeat_at_max();
        let int_at_min = self.state.is_interval_at_min();
        let int_at_max = self.state.is_interval_at_max();
        let show_target_picker = self.state.target_mode == SenderTargetMode::Select;
        let target_open = self.host.target_popover_open(&*cx);
        let tabs = if show_target_picker {
            self.host.tabs(&*cx)
        } else {
            Vec::new()
        };

        div()
            .id("sender-panel")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|panel, ev, window, cx| {
                panel.on_key_down(ev, window, cx);
            }))
            .flex_1()
            .w_full()
            .bg(to_hsla(ui.sender_bg))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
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
                                    i18n("Send now (Ctrl+Enter)"),
                                    ui,
                                )
                                .on_click(cx.listener(
                                    |panel, _, _, cx| {
                                        panel.dispatch(cx);
                                    },
                                )),
                            )
                            .child(if self.state.is_running {
                                create_icon_button(
                                    "sender-stop",
                                    IconName::Stop,
                                    14.0,
                                    26.0,
                                    24.0,
                                    to_hsla(ui.sender_stop),
                                    to_hsla(ui.hover),
                                    i18n("Stop sending"),
                                    ui,
                                )
                                .on_click(cx.listener(|panel, _, _, cx| {
                                    panel.stop_run(cx);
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
                                    i18n("Stop sending"),
                                    ui,
                                )
                                .into_any_element()
                            }),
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
                                    .child(i18n("By:")),
                            )
                            .child(with_metro_tooltip(
                                create_radio("sender-gran-line", is_line, i18n("Line"), ui)
                                    .on_click(cx.listener(|panel, _, _, cx| {
                                        panel.commit_number_edit(cx);
                                        panel.state.granularity = SendGranularity::Line;
                                        cx.notify();
                                    })),
                                i18n("Send by line (append Enter)"),
                                ui,
                            ))
                            .child(with_metro_tooltip(
                                create_radio("sender-gran-char", !is_line, i18n("Char"), ui)
                                    .on_click(cx.listener(|panel, _, _, cx| {
                                        panel.commit_number_edit(cx);
                                        panel.state.granularity = SendGranularity::Char;
                                        cx.notify();
                                    })),
                                i18n("Send character by character"),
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
                                    .child(i18n("Count:")),
                            )
                            .child(self.render_number_input(
                                NumberField::Count,
                                66.0,
                                24.0,
                                None,
                                rep_at_min,
                                rep_at_max,
                                ui,
                                m,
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
                                    .child(i18n("Interval:")),
                            )
                            .child(self.render_number_input(
                                NumberField::Interval,
                                86.0,
                                24.0,
                                Some(interval_unit),
                                int_at_min,
                                int_at_max,
                                ui,
                                m,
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
                                    .child(i18n("Target:")),
                            )
                            .child({
                                let bounds_probe = self.state.target_bounds.clone();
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
                                        .on_click(cx.listener(|panel, _, window, cx| {
                                            panel.host.toggle_target_popover(window, &mut *cx);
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
                                                .child(i18n(self.state.target_mode.label())),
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
                                        |panel, paths: &gpui::ExternalPaths, window, cx| {
                                            cx.stop_propagation();
                                            panel.insert_paths(paths, window, cx);
                                        },
                                    ))
                                    .relative()
                                    .when(is_editor_focused, |el| {
                                        el.child(create_ime_anchor(
                                            cx.entity(),
                                            self.focus_handle.clone(),
                                        ))
                                    })
                                    .size_full()
                                    .overflow_y_scroll()
                                    .restrict_scroll_to_axis()
                                    .track_scroll(&self.scroll_handle)
                                    .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| {
                                        cx.notify();
                                    }))
                                    .bg(to_hsla(ui.sender_bg))
                                    .cursor_text()
                                    .on_click(cx.listener(|panel, _, window, cx| {
                                        window.focus(&panel.focus_handle, cx);
                                        panel.commit_number_edit(cx);
                                        panel.active_field = ActiveField::Editor;
                                        panel.state.cursor = panel.state.buffer.len();
                                        panel.edit_anchor = panel.state.cursor;
                                        panel.ime_marked = None;
                                        panel.caret_on = true;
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
                                                .state
                                                .buffer
                                                .split('\n')
                                                .take(idx)
                                                .map(|s| s.len() + 1)
                                                .sum::<usize>();
                                            let mono_g = mono_family.clone();
                                            let mono_t = mono_family.clone();
                                            let content = self.editor_line_content(
                                                &line,
                                                line_start,
                                                is_cur_line,
                                                ui,
                                            );
                                            let entity: Entity<Panel> = cx.entity();
                                            let down_entity = entity.clone();
                                            let drag_entity = entity.clone();
                                            let up_entity = entity.clone();
                                            let focus_down = self.focus_handle.clone();
                                            let hitbox = create_scrolling_text_hitbox(
                                                SharedString::from(format!(
                                                    "sender-line-{line_start}"
                                                )),
                                                line.clone(),
                                                content,
                                                false,
                                                TextViewport::default(),
                                                None,
                                                move |pos, ev, window, app| {
                                                    window.focus(&focus_down, app);
                                                    down_entity.update(app, |panel, cx| {
                                                        let previous = panel.active_field
                                                            == ActiveField::Editor;
                                                        panel.commit_number_edit(cx);
                                                        panel.active_field = ActiveField::Editor;
                                                        let cursor = line_start + pos;
                                                        if !ev.modifiers.shift || !previous {
                                                            panel.edit_anchor = cursor;
                                                        }
                                                        panel.state.cursor = cursor;
                                                        if ev.click_count >= 2 {
                                                            panel.edit_anchor = 0;
                                                            panel.state.cursor =
                                                                panel.state.buffer.len();
                                                        }
                                                        panel.ime_marked = None;
                                                        panel.edit_dragging = ev.click_count < 2;
                                                        panel.caret_on = true;
                                                        cx.notify();
                                                    });
                                                },
                                                move |pos, app| {
                                                    drag_entity.update(app, |panel, cx| {
                                                        if panel.edit_dragging
                                                            && panel.active_field
                                                                == ActiveField::Editor
                                                        {
                                                            panel.state.cursor = line_start + pos;
                                                            cx.notify();
                                                        }
                                                    });
                                                },
                                                move |app| {
                                                    up_entity.update(app, |panel, _| {
                                                        panel.edit_dragging = false;
                                                    });
                                                },
                                            );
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
                                                        .child(hitbox),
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
                            .child(self.render_scrollbar(ui, cx)),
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
                                        .child(i18n("Select session"))
                                        .child(format!(
                                            "{}/{}",
                                            self.state.selected_tab_ids.len(),
                                            tabs.len()
                                        )),
                                )
                                .children(tabs.into_iter().enumerate().map(|(i, tab)| {
                                    let tid = tab.id.clone();
                                    let checked = self.state.selected_tab_ids.contains(&tid);
                                    create_checkbox(("sender-pick-tab", i), checked, "", ui)
                                        .px(px(10.0))
                                        .h(px(24.0))
                                        .child(
                                            div()
                                                .text_size(px(m.ui_font_size))
                                                .text_color(to_hsla(ui.ink))
                                                .child(tab.title),
                                        )
                                        .on_click(cx.listener(move |panel, _, _, cx| {
                                            if let Some(pos) = panel
                                                .state
                                                .selected_tab_ids
                                                .iter()
                                                .position(|x| x == &tid)
                                            {
                                                panel.state.selected_tab_ids.remove(pos);
                                            } else {
                                                panel.state.selected_tab_ids.push(tid.clone());
                                            }
                                            cx.notify();
                                        }))
                                })),
                        )
                    }),
            )
    }
}
