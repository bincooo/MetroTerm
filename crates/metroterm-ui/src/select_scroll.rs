//! Scrollable select-option viewport with a visible Metro scrollbar on overflow.
use crate::{create_scrollbar_geometry, to_hsla};
use gpui::{
    AnyElement, Bounds, ElementId, InteractiveElement, MouseButton, ParentElement, Pixels,
    ScrollDelta, ScrollHandle, StatefulInteractiveElement, Styled, canvas, div, fill, point,
    prelude::FluentBuilder, px, size,
};
use metroterm_theme::UiTokens;
use std::cell::Cell;
use std::rc::Rc;

/// Persistent scroll and thumb-drag state, shared across render frames.
#[derive(Clone, Default)]
pub struct SelectScrollState {
    handle: ScrollHandle,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    drag: Rc<Cell<Option<(f32, f32, f32)>>>,
}

impl SelectScrollState {
    #[must_use]
    pub fn new(handle: ScrollHandle) -> Self {
        Self {
            handle,
            bounds: Rc::default(),
            drag: Rc::default(),
        }
    }
    #[must_use]
    pub fn handle(&self) -> ScrollHandle {
        self.handle.clone()
    }
    /// Most recently painted scrollbar track, in window coordinates.
    #[must_use]
    pub fn track_bounds(&self) -> Option<Bounds<Pixels>> {
        self.bounds.get()
    }
}

/// Fill a menu's inner area with options. Reserve a 10px track only when its
/// natural height exceeds the actual popup height. Rows remain direct children
/// of the tracked viewport so `ScrollHandle::scroll_to_item` works for trees.
pub fn create_select_scroll_area(
    id: impl Into<ElementId>,
    rows: Vec<AnyElement>,
    state: &SelectScrollState,
    ui: &UiTokens,
    overflow: bool,
) -> gpui::Stateful<gpui::Div> {
    let state_move = state.clone();
    let state_up = state.clone();
    let state_up_out = state.clone();
    let viewport = div()
        .id(id)
        .size_full()
        .min_w_0()
        .overflow_y_scroll()
        .restrict_scroll_to_axis()
        .track_scroll(&state.handle)
        .flex()
        .flex_col()
        .children(rows);
    let mut root = div()
        .id("select-scroll-area")
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .w_full()
        .on_mouse_move(move |event, window, cx| {
            if let Some((start, initial, travel)) = state_move.drag.get() {
                if event.pressed_button != Some(MouseButton::Left) {
                    state_move.drag.set(None);
                    return;
                }
                let max = f32::from(state_move.handle.max_offset().y).max(0.0);
                let y = (initial - (f32::from(event.position.y) - start) / travel.max(1.0) * max)
                    .clamp(-max, 0.0);
                state_move
                    .handle
                    .set_offset(point(state_move.handle.offset().x, px(y)));
                window.refresh();
                cx.stop_propagation();
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, window, _| {
            if state_up.drag.take().is_some() {
                window.refresh();
            }
        })
        .on_mouse_up_out(MouseButton::Left, move |_, window, _| {
            if state_up_out.drag.take().is_some() {
                window.refresh();
            }
        })
        .child(
            div()
                .size_full()
                .when(overflow, |el| el.pr(px(10.0)))
                .child(viewport),
        );
    if overflow {
        let paint = state.clone();
        let click = state.clone();
        let wheel = state.clone();
        let color = to_hsla(ui.sb_thumb);
        root = root.child(
            div()
                .id("select-scrollbar")
                .absolute()
                .right_0()
                .top_0()
                .bottom_0()
                .w(px(10.0))
                .on_scroll(move |ev, window, cx| {
                    let delta = match ev.delta {
                        ScrollDelta::Pixels(p) => f32::from(p.y),
                        ScrollDelta::Lines(p) => p.y * 24.0,
                    };
                    let max = f32::from(wheel.handle.max_offset().y).max(0.0);
                    let next = (f32::from(wheel.handle.offset().y) + delta).clamp(-max, 0.0);
                    wheel
                        .handle
                        .set_offset(point(wheel.handle.offset().x, px(next)));
                    window.refresh();
                    cx.stop_propagation();
                })
                .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                    let Some(bounds) = click.bounds.get() else {
                        return;
                    };
                    let max = f32::from(click.handle.max_offset().y).max(0.0);
                    if max <= 0.0 {
                        return;
                    }
                    let current = f32::from(click.handle.offset().y);
                    let g = create_scrollbar_geometry(f32::from(bounds.size.height), max, current);
                    let y = f32::from(ev.position.y - bounds.origin.y);
                    let initial = if (g.thumb_start..=g.thumb_start + g.thumb_size).contains(&y) {
                        current
                    } else {
                        -((y - g.thumb_size * 0.5 - g.inset) / g.travel.max(1.0)).clamp(0.0, 1.0)
                            * max
                    };
                    click
                        .handle
                        .set_offset(point(click.handle.offset().x, px(initial)));
                    click
                        .drag
                        .set(Some((f32::from(ev.position.y), initial, g.travel)));
                    window.refresh();
                    cx.stop_propagation();
                })
                .child(
                    canvas(
                        move |bounds, _, _| {
                            paint.bounds.set(Some(bounds));
                            (paint.handle.offset().y, paint.handle.max_offset().y)
                        },
                        move |bounds, (offset, maximum), window, _| {
                            let max = f32::from(maximum);
                            if max > 0.0 {
                                let g = create_scrollbar_geometry(
                                    f32::from(bounds.size.height),
                                    max,
                                    f32::from(offset),
                                );
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(
                                            bounds.origin.x + px(2.0),
                                            bounds.origin.y + px(g.thumb_start),
                                        ),
                                        size(px(6.0), px(g.thumb_size)),
                                    ),
                                    color,
                                ));
                            }
                        },
                    )
                    .size_full(),
                ),
        );
    }
    root
}
