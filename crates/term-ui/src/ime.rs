//! Native text input / IME: the anchor overlay shared by the workbench surfaces
//! and the terminal view, and the plumbing for panel text fields.
use gpui::{
    Bounds, Context, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, IntoElement,
    Pixels, Point, Styled, canvas, point, px, size,
};
use std::ops::Range;

/// Full-size transparent canvas that routes platform text input to `view`
/// and keeps IME character coordinates valid while `focus` is focused.
#[must_use]
pub fn create_ime_anchor<V: EntityInputHandler>(
    view: Entity<V>,
    focus: FocusHandle,
) -> impl IntoElement {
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

/// A view whose text fields take platform (IME) text input.
/// [`impl_ime_text_input!`](crate::impl_ime_text_input) implements GPUI's
/// `EntityInputHandler` on top of it.
pub trait ImeTextField: Sized + 'static {
    /// Value receiving text input, `None` while no field is active.
    fn ime_text(&self) -> Option<&str>;
    /// Anchor and caret byte offsets into `text`.
    fn ime_selection(&self, text: &str) -> (usize, usize);
    /// Byte range of the active value still being composed.
    fn ime_marked_range(&self) -> Option<Range<usize>>;
    fn ime_unmark(&mut self);
    /// Commits (`mark == false`) or composes `text`; ranges are UTF-16 offsets.
    fn ime_replace(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        mark: bool,
        new_selection: Option<Range<usize>>,
        cx: &mut Context<Self>,
    );
    /// Caret rectangle for the composition window inside the anchor `element`,
    /// given the value before the caret.
    fn ime_caret_bounds(&self, before: &str, element: Bounds<Pixels>) -> Bounds<Pixels> {
        clamped_caret_bounds(
            element,
            point(px(8.0 + estimated_text_width(before)), px(4.0)),
            px(18.0),
        )
    }
}

/// Approximate advance of `text`, for placing the IME candidate window.
#[must_use]
pub fn estimated_text_width(text: &str) -> f32 {
    text.chars()
        .map(|c| if c.is_ascii() { 7.0 } else { 12.0 })
        .sum()
}

/// A 1px wide caret rectangle at `offset` from the origin of `element`, kept inside it.
#[must_use]
pub fn clamped_caret_bounds(
    element: Bounds<Pixels>,
    offset: Point<Pixels>,
    height: Pixels,
) -> Bounds<Pixels> {
    let x = (element.origin.x + offset.x)
        .min(element.right() - px(1.0))
        .max(element.left());
    let y = (element.origin.y + offset.y)
        .min(element.bottom() - px(1.0))
        .max(element.top());
    Bounds::new(point(x, y), size(px(1.0), height))
}

/// Implements `gpui::EntityInputHandler` for a view that implements [`ImeTextField`].
#[macro_export]
macro_rules! impl_ime_text_input {
    ($view:ty) => {
        impl ::gpui::EntityInputHandler for $view {
            fn text_for_range(
                &mut self,
                range: ::std::ops::Range<usize>,
                adjusted: &mut Option<::std::ops::Range<usize>>,
                _: &mut ::gpui::Window,
                _: &mut ::gpui::Context<Self>,
            ) -> Option<String> {
                let text = $crate::ImeTextField::ime_text(self)?;
                let range = $crate::utf16_range(text, range);
                *adjusted = Some(
                    $crate::byte_to_utf16(text, range.start)
                        ..$crate::byte_to_utf16(text, range.end),
                );
                Some(text[range].to_string())
            }

            fn selected_text_range(
                &mut self,
                _: bool,
                _: &mut ::gpui::Window,
                _: &mut ::gpui::Context<Self>,
            ) -> Option<::gpui::UTF16Selection> {
                let text = $crate::ImeTextField::ime_text(self)?;
                let (anchor, cursor) = $crate::ImeTextField::ime_selection(self, text);
                Some(::gpui::UTF16Selection {
                    range: $crate::byte_to_utf16(text, anchor.min(cursor))
                        ..$crate::byte_to_utf16(text, anchor.max(cursor)),
                    reversed: cursor < anchor,
                })
            }

            fn marked_text_range(
                &self,
                _: &mut ::gpui::Window,
                _: &mut ::gpui::Context<Self>,
            ) -> Option<::std::ops::Range<usize>> {
                let text = $crate::ImeTextField::ime_text(self)?;
                let range = $crate::ImeTextField::ime_marked_range(self)?;
                Some(
                    $crate::byte_to_utf16(text, range.start)
                        ..$crate::byte_to_utf16(text, range.end),
                )
            }

            fn unmark_text(&mut self, _: &mut ::gpui::Window, cx: &mut ::gpui::Context<Self>) {
                $crate::ImeTextField::ime_unmark(self);
                cx.notify();
            }

            fn replace_text_in_range(
                &mut self,
                range: Option<::std::ops::Range<usize>>,
                text: &str,
                _: &mut ::gpui::Window,
                cx: &mut ::gpui::Context<Self>,
            ) {
                $crate::ImeTextField::ime_replace(self, range, text, false, None, cx);
            }

            fn replace_and_mark_text_in_range(
                &mut self,
                range: Option<::std::ops::Range<usize>>,
                text: &str,
                new_selection: Option<::std::ops::Range<usize>>,
                _: &mut ::gpui::Window,
                cx: &mut ::gpui::Context<Self>,
            ) {
                $crate::ImeTextField::ime_replace(self, range, text, true, new_selection, cx);
            }

            fn bounds_for_range(
                &mut self,
                range: ::std::ops::Range<usize>,
                element: ::gpui::Bounds<::gpui::Pixels>,
                _: &mut ::gpui::Window,
                _: &mut ::gpui::Context<Self>,
            ) -> Option<::gpui::Bounds<::gpui::Pixels>> {
                let text = $crate::ImeTextField::ime_text(self)?;
                let before = &text[..$crate::utf16_to_byte(text, range.start)];
                Some($crate::ImeTextField::ime_caret_bounds(
                    self, before, element,
                ))
            }

            fn character_index_for_point(
                &mut self,
                _: ::gpui::Point<::gpui::Pixels>,
                _: &mut ::gpui::Window,
                _: &mut ::gpui::Context<Self>,
            ) -> Option<usize> {
                None
            }

            fn text_length_utf16(
                &mut self,
                _: &mut ::gpui::Window,
                _: &mut ::gpui::Context<Self>,
            ) -> Option<usize> {
                Some($crate::ImeTextField::ime_text(self)?.encode_utf16().count())
            }
        }
    };
}
