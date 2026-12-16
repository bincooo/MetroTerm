//! Native IME adapter for terminal input and the terminal's find field.
use super::*;
use gpui::{ElementInputHandler, EntityInputHandler, UTF16Selection};
use std::ops::Range;

pub(super) fn anchor(view: Entity<TerminalView>, focus: FocusHandle) -> impl IntoElement {
    canvas(
        |bounds, _, _| bounds,
        move |_, bounds, window, cx| {
            window.handle_input(&focus, ElementInputHandler::new(bounds, view.clone()), cx);
            if focus.is_focused(window) {
                window.invalidate_character_coordinates();
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let chars: Vec<u16> = self.ime_preedit.encode_utf16().collect();
        let start = range.start.min(chars.len());
        let end = range.end.min(chars.len()).max(start);
        *adjusted = Some(start..end);
        Some(String::from_utf16_lossy(&chars[start..end]))
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let n = self.ime_preedit.encode_utf16().count();
        Some(UTF16Selection {
            range: n..n,
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        if self.ime_preedit.is_empty() {
            None
        } else {
            Some(0..self.ime_preedit.encode_utf16().count())
        }
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.ime_preedit.clear();
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_preedit.clear();
        if self.find_open {
            let lo = self
                .find_cursor
                .min(self.find_anchor)
                .min(self.find_query.len());
            let hi = self
                .find_cursor
                .max(self.find_anchor)
                .min(self.find_query.len());
            let value = text.lines().next().unwrap_or("");
            if self.find_query.is_char_boundary(lo) && self.find_query.is_char_boundary(hi) {
                self.insert_find_text(lo, hi, value);
                self.session.set_search(self.find_query.clone());
            }
        } else if !text.is_empty() {
            // Match ordinary typing: a committed character clears the old
            // viewport selection before the session scrolls to active output.
            self.clear_selection();
            self.picked_abs_line = None;
            // IME commits are literal UTF-8 text, not terminal paste sequences.
            self.session.send_raw(text.as_bytes().to_vec());
        }
        self.reset_cursor_blink();
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_preedit = text.to_owned();
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if self.find_open {
            if let Some(bounds) = self
                .find_viewport
                .bounds_for_index(self.find_cursor + self.ime_preedit.len())
            {
                return Some(bounds);
            }
            let x = self.find_query[..self.find_cursor.min(self.find_query.len())]
                .chars()
                .map(|c| if c.is_ascii() { 7.0 } else { 12.0 })
                .sum::<f32>();
            return Some(Bounds::new(
                point(
                    (bounds.origin.x + px(6.0 + x)).min(bounds.right() - px(1.0)),
                    bounds.origin.y,
                ),
                size(px(1.0), bounds.size.height),
            ));
        }
        let b = self.last_bounds.unwrap_or(bounds);
        let m = self
            .last_cell_metrics
            .unwrap_or_else(|| CellMetrics::fallback(self.font_size_px));
        Some(Bounds::new(
            point(
                b.origin.x + m.cell_w * f32::from(self.snapshot.cursor.col),
                b.origin.y + m.cell_h * f32::from(self.snapshot.cursor.row),
            ),
            size(px(1.0), m.cell_h),
        ))
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.ime_preedit.encode_utf16().count())
    }
}
