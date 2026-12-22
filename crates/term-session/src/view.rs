//! GPUI rendering for the Session panel entity.
use crate::{Panel, SessionTabKind, SessionTabView};
use gpui::AppContext;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Render, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, canvas,
    div, point, px, size,
};
use std::cell::Cell;
use std::rc::Rc;
use term_i18n::{i18n, i18n_args};
use term_theme::{ColorRgba, MetroThemeMode, UiTokens};
use term_ui::{
    EditableTextColors, IconName, create_drag_preview, create_icon, create_ime_anchor,
    create_menu_row, create_menu_separator, create_panel_filter_bar, create_panel_filter_indicator,
    create_panel_filter_input, create_positioned_menu_panel, create_scrollbar_geometry,
    create_scrolling_text_hitbox, render_editable_text, shimmer_text, to_hsla, ui_text_size,
    with_metro_table_tooltip,
};

/// Dragged Session list row preview.
#[derive(Clone)]
pub struct SessionDrag {
    pub id: String,
    pub label: String,
    pub icon: IconName,
    pub ui: UiTokens,
    pub cursor_offset: gpui::Point<gpui::Pixels>,
}

impl Render for SessionDrag {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .pl(self.cursor_offset.x + px(12.0))
            .pt(self.cursor_offset.y + px(10.0))
            .child(create_drag_preview(self.label.clone(), self.icon, &self.ui))
    }
}

/// Session list context menu rows: (action, icon, label, hint, separator_before).
#[must_use]
pub fn context_menu_rows() -> [(usize, Option<IconName>, &'static str, &'static str, bool); 4] {
    [
        (0, Some(IconName::Rename), "Rename tab…", "", false),
        (5, Some(IconName::Refresh), "Reconnect", "", false),
        (6, Some(IconName::Unplug), "Disconnect", "", false),
        (7, Some(IconName::Close), "Close tab", "Ctrl+Shift+W", true),
    ]
}

fn tab_menu_row(
    id: (&'static str, usize),
    icon: Option<IconName>,
    label: &'static str,
    hint: &'static str,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    create_menu_row(id, gpui::transparent_black())
        .pr(px(10.0))
        .gap(px(8.0))
        .cursor_pointer()
        .hover(|style| style.bg(to_hsla(ui.menu_hover)))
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
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(ui_text_size(12.0))
                .text_color(to_hsla(ui.ink))
                .child(i18n(label)),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_size(ui_text_size(11.0))
                .text_color(to_hsla(ui.muted))
                .child(hint),
        )
}

impl Panel {
    fn render_filter_bar(&self, ui: &UiTokens, cx: &mut Context<Self>) -> AnyElement {
        let focused = self.filter_focused;
        let text = self.state.filter.clone();
        let display = if text.is_empty() && !focused {
            i18n("Filter open tabs").to_string()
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
            SharedString::from("session-filter-hitbox"),
            text,
            content,
            false,
            viewport,
            focused.then_some(cursor),
            move |pos, ev, window, app| {
                window.focus(&focus, app);
                down_entity.update(app, |panel, cx| {
                    panel.activate_filter(cx);
                    let len = panel.state.filter.len();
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
                    if panel.edit_dragging && panel.filter_focused {
                        panel.edit_cursor = pos.min(panel.state.filter.len());
                        cx.notify();
                    }
                });
            },
            move |app| {
                up_entity.update(app, |panel, _| panel.edit_dragging = false);
            },
        );
        create_panel_filter_bar(ui)
            .child(
                create_panel_filter_input("session-filter-input", ui, focused)
                    .when(focused, |el| {
                        el.child(create_ime_anchor(cx.entity(), self.focus_handle.clone()))
                    })
                    .on_click(cx.listener(|panel, _, window, cx| {
                        window.focus(&panel.focus_handle, cx);
                        panel.activate_filter(cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .flex()
                            .items_center()
                            .text_size(ui_text_size(12.0))
                            .text_color(to_hsla(ui.ink))
                            .child(hitbox),
                    )
                    .child(create_panel_filter_indicator(
                        ui,
                        !self.state.filter.is_empty(),
                        to_hsla(ui.control_focus),
                    )),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_row(
        &self,
        idx: usize,
        tab: &SessionTabView,
        is_active: bool,
        active_id: Option<&str>,
        ui: &UiTokens,
        m: &term_theme::MetroMetrics,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (icon_kind, icon_color) = match tab.transport {
            SessionTabKind::Local => (IconName::Terminal, ui.icon_session),
            SessionTabKind::Ssh | SessionTabKind::Telnet | SessionTabKind::RawTcp => {
                (IconName::Server, ui.icon_terminal_tab)
            }
            SessionTabKind::Serial => (
                IconName::Serial,
                if self.host.theme(&*cx).mode == MetroThemeMode::Light {
                    ui.icon_session
                } else {
                    ColorRgba::rgb(0x56adbc)
                },
            ),
        };
        let mut tip = vec![
            (i18n("Name").to_string(), tab.title.clone()),
            (
                i18n("Type").to_string(),
                if tab.transport == SessionTabKind::Local {
                    i18n("Local").to_string()
                } else {
                    tab.transport.transport_badge().to_string()
                },
            ),
            (
                i18n(if tab.transport == SessionTabKind::Local {
                    "Shell"
                } else {
                    "Address"
                })
                .to_string(),
                tab.summary.clone(),
            ),
            (i18n("Status").to_string(), tab.status_label.clone()),
        ];
        if !tab.folder_chain.is_empty() {
            tip.push((i18n("Folder").to_string(), tab.folder_chain.join(" / ")));
        }
        let drag = SessionDrag {
            id: tab.id.clone(),
            label: tab.title.clone(),
            icon: icon_kind,
            ui: *ui,
            cursor_offset: point(px(0.0), px(0.0)),
        };
        let drop_id = tab.id.clone();
        let drop_highlight = drop_id.clone();
        let context_id = tab.id.clone();
        let activate_id = tab.id.clone();
        let drag_line = to_hsla(ui.control_focus);
        let agent = tab.agent.clone();
        let active_id = active_id.map(str::to_owned);
        let row = with_metro_table_tooltip(
            div()
                .id(("open-sess-row", idx))
                .drag_over::<SessionDrag>(move |style, drag, _, _| {
                    if active_id.as_deref() != Some(drag.id.as_str()) && drag.id != drop_highlight {
                        style.border_t_2().border_color(drag_line)
                    } else {
                        style
                    }
                })
                .on_drag(drag, |info: &SessionDrag, offset, _, cx| {
                    let mut preview = info.clone();
                    preview.cursor_offset = offset;
                    cx.new(|_| preview)
                })
                .on_drop(cx.listener(move |panel, drag: &SessionDrag, _, cx| {
                    cx.stop_propagation();
                    panel.host.reorder_tab(&drag.id, &drop_id, &mut *cx);
                }))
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
                    cx.listener(move |panel, ev: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        panel.open_context(context_id.clone(), ev, window, cx);
                    }),
                )
                .on_click(cx.listener(move |panel, _, window, cx| {
                    panel.host.activate_tab(&activate_id, &mut *cx);
                    panel.host.focus_active_terminal(window, &mut *cx);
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
                                .child(create_icon(icon_kind, 15.0, to_hsla(icon_color)))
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
                                .child(tab.summary.clone()),
                        )
                        .child(div().flex_shrink_0().w(px(6.0)).h(px(6.0)).bg(to_hsla(
                            if tab.alive {
                                ui.accent_online
                            } else {
                                ui.muted
                            },
                        ))),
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
                            .child(self.host.render_agent_indicator(
                                idx,
                                &agent.state,
                                ui,
                                &mut *cx,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(m.ui_font_size))
                                    .text_color(to_hsla(ui.muted))
                                    .map(|el| {
                                        // Light flows over the name only while the agent runs a task.
                                        if agent.state == "working" {
                                            el.child(shimmer_text(
                                                ("open-sess-agent-name", idx),
                                                agent.name,
                                                to_hsla(ui.ink_active),
                                            ))
                                        } else {
                                            el.child(agent.name)
                                        }
                                    }),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(m.ui_font_size))
                                    .text_color(to_hsla(ui.muted))
                                    .child(agent.label),
                            ),
                    )
                }),
            tip,
            ui,
        );
        row.into_any_element()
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

    /// Render the in-window Session list context menu for the app popover layer.
    pub fn render_context_menu(
        &self,
        ui: &UiTokens,
        x: f32,
        y: f32,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(target) = self.state.context_target.clone() else {
            return div().into_any_element();
        };
        create_positioned_menu_panel("popover-session-list", ui, x, y, width)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .children(context_menu_rows().into_iter().map(
                |(action, icon, label, hint, separator_before)| {
                    let target = target.clone();
                    let row =
                        tab_menu_row(("session-list-menu-item", action), icon, label, hint, ui)
                            .on_click(cx.listener(move |panel, _, window, cx| {
                                panel.handle_menu_action(&target, action, window, cx);
                            }));
                    div()
                        .flex()
                        .flex_col()
                        .when(separator_before, |el| el.child(create_menu_separator(ui)))
                        .child(row)
                },
            ))
            .into_any_element()
    }
}

impl SessionTabKind {
    fn transport_badge(self) -> &'static str {
        match self {
            Self::Local => "LOCAL",
            Self::Ssh => "SSH",
            Self::Telnet => "TELNET",
            Self::RawTcp => "TCP",
            Self::Serial => "SERIAL",
        }
    }
}

impl Render for Panel {
    fn render(&mut self, _window: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.host.theme(&*cx);
        let ui = theme.ui;
        let m = theme.metrics;
        let active_id = self.host.active_tab_id(&*cx);
        let q = self.state.filter.trim().to_lowercase();
        let tabs: Vec<SessionTabView> = self
            .host
            .tabs(&*cx)
            .into_iter()
            .filter(|tab| {
                q.is_empty()
                    || tab.title.to_lowercase().contains(&q)
                    || tab.summary.to_lowercase().contains(&q)
            })
            .collect();
        let count = tabs.len();
        let filter_bar = self.render_filter_bar(&ui, cx);
        let rows = div()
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
                    .track_scroll(&self.scroll_handle)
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
                            .child(i18n_args(
                                "{count} open tabs",
                                &[("count", &count.to_string())],
                            )),
                    )
                    .children(tabs.iter().enumerate().map(|(idx, tab)| {
                        let is_active = active_id.as_deref() == Some(tab.id.as_str());
                        self.render_row(idx, tab, is_active, active_id.as_deref(), &ui, &m, cx)
                    })),
            )
            .child(self.render_scrollbar(&ui, cx));
        div()
            .id("session-panel")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|panel, ev, window, cx| {
                panel.on_key_down(ev, window, cx);
            }))
            .flex_1()
            .w_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(filter_bar)
            .child(rows)
    }
}
