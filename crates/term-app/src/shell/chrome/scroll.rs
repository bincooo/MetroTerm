use super::*;

impl Workbench {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn apply_vertical_wheel_to_handle(
        handle: &ScrollHandle,
        ev: &ScrollEvent,
    ) {
        let dy = match ev.delta {
            ScrollDelta::Lines(pt) => pt.y * 28.0,
            ScrollDelta::Pixels(pt) => pt.y / px(1.0),
        };
        if dy.abs() <= 0.1 {
            return;
        }
        let cur = handle.offset();
        let max_y = (handle.max_offset().y / px(1.0)).max(0.0);
        let next_y = ((cur.y / px(1.0)) + dy).clamp(-max_y, 0.0);
        handle.set_offset(point(cur.x, px(next_y)));
    }

    pub(in crate::shell) fn update_scrollbar_drag(&mut self, x: f32, y: f32) {
        if let Some(DragTarget::ScrollbarThumb {
            id,
            horizontal,
            start_mouse,
            start_offset,
            travel,
        }) = self.drag_target
        {
            let handle = self.scroll_handle_for(id).clone();
            let current = handle.offset();
            let max_offset = if horizontal {
                handle.max_offset().x / px(1.0)
            } else {
                handle.max_offset().y / px(1.0)
            };
            let position = if horizontal { x } else { y };
            let next = (start_offset - (position - start_mouse) / travel.max(1.0) * max_offset)
                .clamp(-max_offset, 0.0);
            if horizontal {
                handle.set_offset(point(px(next), current.y));
            } else {
                handle.set_offset(point(current.x, px(next)));
            }
        }
    }

    /// Unified global vertical Metro scrollbar (`10px` track, `2px` inset, `6px` `0px`-radius thumb).
    pub(in crate::shell) fn render_metro_v_scrollbar(
        &self,
        sb_id: ScrollbarId,
        top_inset_px: f32,
        bottom_inset_px: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let handle = self.scroll_handle_for(sb_id).clone();
        let handle_paint = handle.clone();
        let handle_click = handle.clone();
        let is_dragging = matches!(
            self.drag_target,
            Some(DragTarget::ScrollbarThumb { id, .. }) if id == sb_id
        );
        let is_hovered = self.hovered_scrollbar == Some(sb_id);
        let thumb_col = if is_dragging {
            to_hsla(ui.sb_thumb_active)
        } else if is_hovered {
            to_hsla(ui.sb_thumb_hover)
        } else {
            to_hsla(ui.sb_thumb)
        };
        let has_overflow = handle.max_offset().y > px(1.0);
        let weak_self = cx.entity().downgrade();
        let track_bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let track_prepaint = track_bounds.clone();

        div()
            .absolute()
            .top(px(top_inset_px))
            .right_0()
            .bottom(px(bottom_inset_px))
            .w(px(10.0))
            .child(
                canvas(
                    move |bounds, window, _cx| {
                        track_prepaint.set(Some(bounds));
                        let now_overflow = handle_paint.max_offset().y > px(1.0);
                        if now_overflow != has_overflow {
                            let w = weak_self.clone();
                            window.on_next_frame(move |_, app| {
                                let _ = w.update(app, |_, vcx| vcx.notify());
                            });
                        }
                        (
                            handle_paint.offset().y / px(1.0),
                            handle_paint.max_offset().y / px(1.0),
                        )
                    },
                    move |bounds: Bounds<Pixels>,
                          (off_y, max_y): (f32, f32),
                          window: &mut Window,
                          _cx| {
                        if max_y <= 1.0 {
                            return;
                        }
                        let geometry = create_scrollbar_geometry(bounds.size.height / px(1.0), max_y, off_y);
                        let thumb_h = geometry.thumb_size;
                        let top_px = geometry.thumb_start;
                        window.paint_quad(fill(
                            Bounds::new(
                                point(bounds.origin.x + px(2.0), bounds.origin.y + px(top_px)),
                                size(px(6.0), px(thumb_h)),
                            ),
                            thumb_col,
                        ));
                    },
                )
                .size_full(),
            )
            .when(has_overflow, |el| {
                let handle_wheel = handle.clone();
                el.child(
                    div()
                        .id(("metro-sb-v", sb_id as usize))
                        .occlude()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .cursor_default()
                        .on_scroll(cx.listener(move |_, ev: &ScrollEvent, _, cx| {
                            cx.stop_propagation();
                            Self::apply_vertical_wheel_to_handle(&handle_wheel, ev);
                            cx.notify();
                        }))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            let next = if *hovered { Some(sb_id) } else { None };
                            if this.hovered_scrollbar != next {
                                this.hovered_scrollbar = next;
                                cx.notify();
                            }
                        }))
                        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                            if matches!(this.drag_target, Some(DragTarget::ScrollbarThumb { id, .. }) if id == sb_id) {
                                this.update_scrollbar_drag(ev.position.x / px(1.0), ev.position.y / px(1.0));
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .on_mouse_up(MouseButton::Left, cx.listener(move |this, _: &MouseUpEvent, _, cx| {
                            if matches!(this.drag_target, Some(DragTarget::ScrollbarThumb { id, .. }) if id == sb_id) {
                                this.drag_target = None;
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let max_y = (handle_click.max_offset().y / px(1.0)).max(1.0);
                                let Some(b) = track_bounds.get() else { return; };
                                let cur_off = handle_click.offset().y / px(1.0);
                                let geometry = create_scrollbar_geometry(b.size.height / px(1.0), max_y, cur_off);
                                let thumb_h = geometry.thumb_size;
                                let track_h = geometry.track_size;
                                let thumb_top = geometry.thumb_start;
                                let rel_y = (ev.position.y / px(1.0))
                                    - (b.origin.y / px(1.0));
                                let start_off =
                                    if rel_y >= thumb_top && rel_y <= thumb_top + thumb_h {
                                        cur_off
                                    } else {
                                        let click_frac = ((rel_y - thumb_h * 0.5 - geometry.inset)
                                            / (track_h - thumb_h).max(1.0))
                                        .clamp(0.0, 1.0);
                                        let next_off = -(click_frac * max_y);
                                        let cur_pt = handle_click.offset();
                                        handle_click.set_offset(point(cur_pt.x, px(next_off)));
                                        next_off
                                    };
                                this.drag_target = Some(DragTarget::ScrollbarThumb {
                                    id: sb_id,
                                    horizontal: false,
                                    start_mouse: ev.position.y / px(1.0),
                                    start_offset: start_off,
                                    travel: (track_h - thumb_h).max(1.0),
                                });
                                cx.notify();
                            }),
                        ),
                )
            })
    }

    /// Unified global horizontal Metro scrollbar (`10px` track, `2px` inset, `6px` `0px`-radius thumb).
    #[allow(dead_code)]
    pub(in crate::shell) fn render_metro_h_scrollbar(
        &self,
        sb_id: ScrollbarId,
        left_inset_px: f32,
        right_inset_px: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let handle = self.scroll_handle_for(sb_id).clone();
        let handle_paint = handle.clone();
        let handle_click = handle.clone();
        let is_dragging = matches!(
            self.drag_target,
            Some(DragTarget::ScrollbarThumb { id, .. }) if id == sb_id
        );
        let is_hovered = self.hovered_scrollbar == Some(sb_id);
        let thumb_col = if is_dragging {
            to_hsla(ui.sb_thumb_active)
        } else if is_hovered {
            to_hsla(ui.sb_thumb_hover)
        } else {
            to_hsla(ui.sb_thumb)
        };
        let has_overflow = handle.max_offset().x > px(1.0);
        let weak_self = cx.entity().downgrade();
        let track_bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let track_prepaint = track_bounds.clone();

        div()
            .absolute()
            .left(px(left_inset_px))
            .right(px(right_inset_px))
            .bottom_0()
            .h(px(10.0))
            .child(
                canvas(
                    move |bounds, window, _cx| {
                        track_prepaint.set(Some(bounds));
                        let now_overflow = handle_paint.max_offset().x > px(1.0);
                        if now_overflow != has_overflow {
                            let w = weak_self.clone();
                            window.on_next_frame(move |_, app| {
                                let _ = w.update(app, |_, vcx| vcx.notify());
                            });
                        }
                        (
                            handle_paint.offset().x / px(1.0),
                            handle_paint.max_offset().x / px(1.0),
                        )
                    },
                    move |bounds: Bounds<Pixels>,
                          (off_x, max_x): (f32, f32),
                          window: &mut Window,
                          _cx| {
                        if max_x <= 1.0 {
                            return;
                        }
                        let geometry = create_scrollbar_geometry(bounds.size.width / px(1.0), max_x, off_x);
                        let thumb_w = geometry.thumb_size;
                        let left_px = geometry.thumb_start;
                        window.paint_quad(fill(
                            Bounds::new(
                                point(bounds.origin.x + px(left_px), bounds.origin.y + px(2.0)),
                                size(px(thumb_w), px(6.0)),
                            ),
                            thumb_col,
                        ));
                    },
                )
                .size_full(),
            )
            .when(has_overflow, |el| {
                let h_handle_wheel = handle.clone();
                let v_handle_wheel = self.scrolls.scroll_snippets.clone();
                el.child(
                    div()
                        .id(("metro-sb-h", sb_id as usize))
                        .occlude()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .cursor_default()
                        .on_scroll(cx.listener(move |_, ev: &ScrollEvent, _, cx| {
                            cx.stop_propagation();
                            if ev.modifiers.shift {
                                let dx = match ev.delta {
                                    ScrollDelta::Lines(pt) => pt.y * 28.0,
                                    ScrollDelta::Pixels(pt) => pt.y / px(1.0),
                                };
                                if dx.abs() > 0.1 {
                                    let cur = h_handle_wheel.offset();
                                    let max_x = (h_handle_wheel.max_offset().x / px(1.0)).max(0.0);
                                    let next_x = ((cur.x / px(1.0)) + dx).clamp(-max_x, 0.0);
                                    h_handle_wheel.set_offset(point(px(next_x), cur.y));
                                }
                            } else {
                                // Default wheel action on scrollbars is strictly vertical up/down.
                                Self::apply_vertical_wheel_to_handle(&v_handle_wheel, ev);
                            }
                            cx.notify();
                        }))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            let next = if *hovered { Some(sb_id) } else { None };
                            if this.hovered_scrollbar != next {
                                this.hovered_scrollbar = next;
                                cx.notify();
                            }
                        }))
                        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                            if matches!(this.drag_target, Some(DragTarget::ScrollbarThumb { id, .. }) if id == sb_id) {
                                this.update_scrollbar_drag(ev.position.x / px(1.0), ev.position.y / px(1.0));
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .on_mouse_up(MouseButton::Left, cx.listener(move |this, _: &MouseUpEvent, _, cx| {
                            if matches!(this.drag_target, Some(DragTarget::ScrollbarThumb { id, .. }) if id == sb_id) {
                                this.drag_target = None;
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let max_x = (handle_click.max_offset().x / px(1.0)).max(1.0);
                                let Some(b) = track_bounds.get() else { return; };
                                let cur_off = handle_click.offset().x / px(1.0);
                                let geometry = create_scrollbar_geometry(b.size.width / px(1.0), max_x, cur_off);
                                let thumb_w = geometry.thumb_size;
                                let track_w = geometry.track_size;
                                let thumb_left = geometry.thumb_start;
                                let rel_x = (ev.position.x / px(1.0))
                                    - (b.origin.x / px(1.0));
                                let start_off =
                                    if rel_x >= thumb_left && rel_x <= thumb_left + thumb_w {
                                        cur_off
                                    } else {
                                        let click_frac = ((rel_x - thumb_w * 0.5 - geometry.inset)
                                            / (track_w - thumb_w).max(1.0))
                                        .clamp(0.0, 1.0);
                                        let next_off = -(click_frac * max_x);
                                        let cur_pt = handle_click.offset();
                                        handle_click.set_offset(point(px(next_off), cur_pt.y));
                                        next_off
                                    };
                                this.drag_target = Some(DragTarget::ScrollbarThumb {
                                    id: sb_id,
                                    horizontal: true,
                                    start_mouse: ev.position.x / px(1.0),
                                    start_offset: start_off,
                                    travel: (track_w - thumb_w).max(1.0),
                                });
                                cx.notify();
                            }),
                        ),
                )
            })
    }
}
