//! Shared Monitor widgets: search field, context menus, scrollbar and root render.
use crate::{MonitorProcessAction, Panel};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, Render,
    StatefulInteractiveElement, Styled, canvas, div, point, px, size,
};
use std::cell::Cell;
use std::rc::Rc;
use term_i18n::i18n;
use term_theme::UiTokens;
use term_ui::{
    EditableTextColors, IconName, create_form_field, create_icon, create_icon_button,
    create_ime_anchor, create_menu_row, create_positioned_menu_panel,
    create_positioned_select_menu, create_scrollbar_geometry, create_scrolling_text_hitbox,
    create_select_option, create_select_scroll_area, create_select_value, render_editable_text,
    to_hsla, ui_text_size,
};

impl Panel {
    pub(crate) fn render_search_field(&self, ui: &UiTokens, cx: &mut Context<Self>) -> AnyElement {
        let focused = self.search_focused;
        let text = self.state.query.clone();
        let display = if text.is_empty() && !focused {
            i18n("Search PID, name or user").to_string()
        } else {
            text.clone()
        };
        let (anchor, cursor) = self.edit_selection(&text);
        let selection = (anchor != cursor).then(|| (anchor.min(cursor), anchor.max(cursor)));
        let content = render_editable_text(
            &text,
            &display,
            focused,
            cursor,
            selection,
            focused && self.caret_on,
            EditableTextColors {
                text: to_hsla(ui.ink),
                caret: to_hsla(ui.caret),
                selection: to_hsla(ui.control_focus),
                placeholder: to_hsla(ui.placeholder),
            },
        );
        let viewport = self.text_viewport.borrow().clone();
        let focus = self.focus_handle.clone();
        let entity = cx.entity();
        let down_entity = entity.clone();
        let drag_entity = entity.clone();
        let up_entity = entity;
        let hitbox = create_scrolling_text_hitbox(
            "monitor-search-hitbox",
            text,
            content,
            false,
            viewport,
            focused.then_some(cursor),
            move |pos, ev, window, app| {
                window.focus(&focus, app);
                down_entity.update(app, |panel, cx| {
                    panel.search_focused = true;
                    let len = panel.state.query.len();
                    let cursor = pos.min(len);
                    panel.edit_cursor = cursor;
                    if !ev.modifiers.shift {
                        panel.edit_anchor = cursor;
                    }
                    if ev.click_count >= 2 {
                        panel.edit_anchor = 0;
                        panel.edit_cursor = len;
                    }
                    panel.edit_dragging = ev.click_count < 2;
                    panel.ime_marked = None;
                    panel.caret_on = true;
                    cx.notify();
                });
            },
            move |pos, app| {
                drag_entity.update(app, |panel, cx| {
                    if panel.edit_dragging && panel.search_focused {
                        panel.edit_cursor = pos.min(panel.state.query.len());
                        cx.notify();
                    }
                });
            },
            move |app| {
                up_entity.update(app, |panel, _| panel.edit_dragging = false);
            },
        );
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(4.0))
            .py(px(3.0))
            .child(
                create_form_field(
                    div()
                        .id("monitor-search")
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h(px(28.0))
                        .px(px(8.0)),
                    ui,
                    focused,
                )
                .when(focused, |el| {
                    el.child(create_ime_anchor(cx.entity(), self.focus_handle.clone()))
                })
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(ui_text_size(12.0))
                .cursor_text()
                .on_click(cx.listener(|panel, _, window, cx| {
                    panel.search_focused = true;
                    panel.edit_cursor = panel.state.query.len();
                    panel.edit_anchor = panel.edit_cursor;
                    window.focus(&panel.focus_handle, cx);
                    cx.notify();
                }))
                .child(create_icon(IconName::Search, 14.0, to_hsla(ui.muted)))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .child(hitbox),
                )
                .when(!self.state.query.is_empty(), |el| {
                    el.child(
                        create_icon_button(
                            "monitor-search-clear",
                            IconName::Close,
                            12.0,
                            20.0,
                            20.0,
                            to_hsla(ui.muted),
                            to_hsla(ui.hover),
                            i18n("Clear search"),
                            ui,
                        )
                        .on_click(cx.listener(|panel, _, window, cx| {
                            panel.state.query.clear();
                            panel.search_focused = true;
                            panel.edit_cursor = 0;
                            panel.edit_anchor = 0;
                            window.focus(&panel.focus_handle, cx);
                            cx.stop_propagation();
                            cx.notify();
                        })),
                    )
                }),
            )
            .child(
                create_icon_button(
                    "monitor-search-close",
                    IconName::Close,
                    14.0,
                    24.0,
                    24.0,
                    to_hsla(ui.muted),
                    to_hsla(ui.hover),
                    i18n("Close process search"),
                    ui,
                )
                .on_click(cx.listener(|panel, _, _, cx| {
                    panel.state.search_open = false;
                    panel.state.query.clear();
                    panel.search_focused = false;
                    cx.stop_propagation();
                    cx.notify();
                })),
            )
            .into_any_element()
    }

    pub(crate) fn render_scrollbar(&self, ui: &UiTokens, cx: &mut Context<Self>) -> AnyElement {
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
                        handle_click.set_offset(point(cur.x, px(-rel * max)));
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
                                point(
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

    /// Render the in-window process context menu for the app's popover layer.
    pub fn render_process_menu(
        &self,
        ui: &UiTokens,
        x: f32,
        y: f32,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(target) = self.state.process_target.clone() else {
            return div().into_any_element();
        };
        let rows: [(MonitorProcessAction, IconName, &'static str, &'static str); 5] = [
            (
                MonitorProcessAction::Terminate,
                IconName::Stop,
                "Stop (SIGTERM)",
                "Del",
            ),
            (
                MonitorProcessAction::Kill,
                IconName::Close,
                "Kill (SIGKILL)",
                "Shift+Del",
            ),
            (
                MonitorProcessAction::CopyPid,
                IconName::Copy,
                "Copy PID",
                "",
            ),
            (
                MonitorProcessAction::CopyName,
                IconName::Copy,
                "Copy name",
                "",
            ),
            (
                MonitorProcessAction::CopyCommand,
                IconName::Copy,
                "Copy command line",
                "",
            ),
        ];
        create_positioned_menu_panel("popover-monitor-process", ui, x, y, width)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(rows.into_iter().map(|(action, icon, label, hint)| {
                let enabled = action.permitted(Some(&target));
                create_menu_row(
                    ("monitor-process-menu-item", action as usize),
                    gpui::transparent_black(),
                )
                .pr(px(10.0))
                .gap(px(8.0))
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .hover(|style| style.bg(to_hsla(ui.menu_hover)))
                })
                .child(create_icon(
                    icon,
                    14.0,
                    to_hsla(if enabled {
                        ui.muted
                    } else {
                        ui.stepper_disabled
                    }),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(ui_text_size(12.0))
                        .text_color(to_hsla(if enabled { ui.ink } else { ui.stepper_disabled }))
                        .child(i18n(label)),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(ui_text_size(11.0))
                        .text_color(to_hsla(ui.muted))
                        .child(hint),
                )
                .when(enabled, |el| {
                    el.on_click(cx.listener(move |panel, _, window, cx| {
                        panel.monitor_process_action(action, window, cx);
                    }))
                })
            }))
            .into_any_element()
    }

    /// Render the in-window sampling interval menu for the app's popover layer.
    pub fn render_interval_menu(
        &self,
        ui: &UiTokens,
        left: f32,
        top: f32,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows: Vec<AnyElement> = [1u64, 2, 5]
            .into_iter()
            .enumerate()
            .map(|(i, secs)| {
                create_select_option(
                    ("monitor-interval-option", i),
                    ui,
                    self.state.interval_secs == secs,
                )
                .on_click(cx.listener(move |panel, _, _, cx| {
                    panel.set_interval(secs, cx);
                    panel.host.close_popovers(&mut *cx);
                    cx.notify();
                }))
                .child(create_select_value(format!("{secs} s")))
                .into_any_element()
            })
            .collect();
        create_positioned_select_menu("monitor-interval-menu", ui, left, top, width, height)
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(create_select_scroll_area(
                "monitor-select-list",
                rows,
                &self.state.select_scroll,
                ui,
                false,
            ))
            .into_any_element()
    }
}

/// Process context menu rows: (icon, label, hint, action).
#[must_use]
pub fn context_menu_rows() -> [(IconName, &'static str, &'static str, MonitorProcessAction); 5] {
    [
        (
            IconName::Stop,
            "Stop (SIGTERM)",
            "Del",
            MonitorProcessAction::Terminate,
        ),
        (
            IconName::Close,
            "Kill (SIGKILL)",
            "Shift+Del",
            MonitorProcessAction::Kill,
        ),
        (
            IconName::Copy,
            "Copy PID",
            "",
            MonitorProcessAction::CopyPid,
        ),
        (
            IconName::Copy,
            "Copy name",
            "",
            MonitorProcessAction::CopyName,
        ),
        (
            IconName::Copy,
            "Copy command line",
            "",
            MonitorProcessAction::CopyCommand,
        ),
    ]
}

impl Render for Panel {
    fn render(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.state.visibility_subscription.is_none() {
            self.state.window_visible = window.is_visible();
            self.state.visibility_subscription = Some(cx.observe_window_visibility(
                window,
                |panel, visibility, _window, cx| {
                    panel.state.window_visible = visibility.is_visible();
                    if visibility.is_visible() {
                        panel.sample(cx);
                    }
                    panel.poll(cx);
                    cx.notify();
                },
            ));
        } else {
            self.state.window_visible = window.is_visible();
        }
        div()
            .id("monitor-panel")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|panel, ev, window, cx| {
                panel.on_key_down(ev, window, cx);
            }))
            .flex_1()
            .w_full()
            .overflow_hidden()
            .child(self.render_monitor_tab(cx))
    }
}
