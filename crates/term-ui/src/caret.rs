//! Shared caret blink state for text input surfaces.
//!
//! A [`CaretBlink`] holds only the visible/hidden phase; every input host owns
//! one instance and a single global tick advances them so all carets share one
//! rhythm. Whether a caret may actually be drawn is decided by
//! [`caret_visible`] from render-time focus facts.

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
}
