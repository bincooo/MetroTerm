//! Shared caret blink state and render-time focus facts for text input surfaces.
//!
//! A [`CaretBlink`] holds only the visible/hidden phase; every input host owns
//! one instance and a single global tick advances them so all carets share one
//! rhythm. Whether a caret may actually be drawn is decided by
//! [`caret_visible`] / [`CaretFocus`] from render-time focus facts.

use gpui::{FocusHandle, Window};

/// Visible/hidden phase of an input caret. Initial state is visible so a
/// freshly focused field shows its caret immediately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaretBlink {
    visible: bool,
}

impl Default for CaretBlink {
    fn default() -> Self {
        Self::new()
    }
}

impl CaretBlink {
    #[must_use]
    pub const fn new() -> Self {
        Self { visible: true }
    }

    /// An activity event (focus, typing, click, paste, programmatic rewrite):
    /// show the caret and restart the visible phase.
    pub fn reset(&mut self) {
        self.visible = true;
    }

    /// One global-tick step; flips the phase. Hosts only call this while they
    /// have an active input, so an idle surface never toggles.
    pub fn tick(&mut self) {
        self.visible = !self.visible;
    }

    #[must_use]
    pub const fn visible(&self) -> bool {
        self.visible
    }
}

/// Render-time focus facts for caret and selection painting. Captured at the
/// top of each window's `Render::render` and passed into render helpers so
/// drawing never trusts stale active-input flags alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaretFocus {
    /// The control's focus handle currently holds window focus.
    pub focused: bool,
    /// The window is OS-active.
    pub window_active: bool,
}

impl CaretFocus {
    #[must_use]
    pub fn new(handle: &FocusHandle, window: &Window) -> Self {
        Self {
            focused: handle.is_focused(window),
            window_active: window.is_window_active(),
        }
    }

    /// Whether a field is active and its control holds window focus.
    #[must_use]
    pub const fn field_focused(self, field_active: bool) -> bool {
        field_active && self.focused
    }

    /// Whether a field that is active in this focus context may paint its
    /// caret: focused field, active window, collapsed selection and a visible
    /// blink phase.
    #[must_use]
    pub fn caret_paintable(
        self,
        field_active: bool,
        selection: Option<(usize, usize)>,
        blink_visible: bool,
    ) -> bool {
        caret_visible(
            self.field_focused(field_active),
            self.window_active,
            selection,
            blink_visible,
        )
    }

    /// Selection highlight shows only while the field is focused in an active
    /// window; the anchor/cursor data itself is always kept.
    #[must_use]
    pub fn visible_selection(
        self,
        field_active: bool,
        selection: Option<(usize, usize)>,
    ) -> Option<(usize, usize)> {
        visible_selection(
            self.field_focused(field_active),
            self.window_active,
            selection,
        )
    }
}

/// Whether a caret may be drawn: the control holds window focus, the window
/// is OS-active, the selection (if any) is collapsed and the blink phase is
/// visible. A non-empty selection suppresses the caret so the highlight and
/// the caret never compete; the data behind a hidden selection survives.
#[must_use]
pub fn caret_visible(
    focused: bool,
    window_active: bool,
    selection: Option<(usize, usize)>,
    blink_visible: bool,
) -> bool {
    focused
        && window_active
        && blink_visible
        && selection.is_none_or(|(anchor, cursor)| anchor == cursor)
}

/// Selection highlight shows only while the field is focused in an active
/// window; the anchor/cursor data itself is always kept.
#[must_use]
pub fn visible_selection(
    field_focused: bool,
    window_active: bool,
    selection: Option<(usize, usize)>,
) -> Option<(usize, usize)> {
    (field_focused && window_active)
        .then_some(selection)
        .flatten()
}

/// Normalized non-empty selection range, or `None` when the selection is
/// collapsed. Renderers and focus predicates only care about the ordered span.
#[must_use]
pub fn selection_range(anchor: usize, cursor: usize) -> Option<(usize, usize)> {
    (anchor != cursor).then(|| (anchor.min(cursor), anchor.max(cursor)))
}

#[cfg(test)]
mod caret_tests {
    use super::*;

    #[test]
    fn caret_blink_starts_visible_and_flips_each_tick() {
        let mut blink = CaretBlink::new();
        assert!(blink.visible());
        blink.tick();
        assert!(!blink.visible());
        blink.tick();
        assert!(blink.visible());
    }

    #[test]
    fn caret_activity_reset_shows_and_restarts_the_phase() {
        let mut blink = CaretBlink::new();
        blink.tick();
        blink.tick();
        assert!(blink.visible());
        blink.tick();
        assert!(!blink.visible());
        // Typing mid-hidden phase must surface the caret again immediately.
        blink.reset();
        assert!(blink.visible());
        // The restarted phase then flips on the next tick like any other.
        blink.tick();
        assert!(!blink.visible());
    }

    #[test]
    fn caret_is_hidden_while_the_window_is_inactive() {
        assert!(!caret_visible(true, false, None, true));
        assert!(caret_visible(true, true, None, true));
    }

    #[test]
    fn caret_is_hidden_while_a_selection_is_open_and_returns_after_collapse() {
        assert!(!caret_visible(true, true, Some((0, 3)), true));
        assert!(caret_visible(true, true, Some((2, 2)), true));
        assert!(caret_visible(true, true, None, true));
    }

    #[test]
    fn caret_requires_focus_and_a_visible_blink_phase() {
        assert!(!caret_visible(false, true, None, true));
        assert!(!caret_visible(true, true, None, false));
    }

    #[test]
    fn selection_highlight_hides_on_blur_and_keeps_the_anchor_cursor_data() {
        assert_eq!(visible_selection(true, true, Some((1, 4))), Some((1, 4)));
        assert_eq!(visible_selection(true, false, Some((1, 4))), None);
        assert_eq!(visible_selection(false, true, Some((1, 4))), None);
        assert_eq!(visible_selection(true, true, None), None);
    }

    #[test]
    fn caret_focus_combines_field_activity_with_focus_and_window_activity() {
        let active = CaretFocus {
            focused: true,
            window_active: true,
        };
        assert!(active.caret_paintable(true, None, true));
        assert!(!active.caret_paintable(false, None, true));
        assert_eq!(active.visible_selection(true, Some((1, 4))), Some((1, 4)));
        assert_eq!(active.visible_selection(false, Some((1, 4))), None);

        let blurred = CaretFocus {
            focused: false,
            window_active: true,
        };
        assert!(!blurred.caret_paintable(true, None, true));
        assert_eq!(blurred.visible_selection(true, Some((1, 4))), None);

        let inactive = CaretFocus {
            focused: true,
            window_active: false,
        };
        assert!(!inactive.caret_paintable(true, None, true));
        assert_eq!(inactive.visible_selection(true, Some((1, 4))), None);
    }
}
