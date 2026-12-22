//! Native text-input / IME anchor overlay shared by the workbench surfaces
//! and the terminal view.
use gpui::{
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, IntoElement, Styled, canvas,
};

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
