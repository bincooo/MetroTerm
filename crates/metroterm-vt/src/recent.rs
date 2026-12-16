//! Bounded tail extraction from the active terminal buffer without moving its viewport.

/// Output contains at most the requested newest physical rows and the supplied byte budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentText {
    pub text: String,
    pub rows: usize,
    /// True when older requested rows were omitted to fit the byte budget.
    pub truncated: bool,
}

#[cfg(test)]
mod tests {
    use crate::*;
    use metroterm_theme::TerminalScheme;
    fn terminal() -> TerminalEmulator {
        TerminalEmulator::new(
            TerminalGridSize {
                cols: 20,
                rows: 2,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            TerminalScheme::dark(),
            50,
        )
        .unwrap()
    }
    #[test]
    fn newest_rows_do_not_move_user_viewport() {
        let mut emu = terminal();
        emu.feed_bytes(b"one\r\ntwo\r\nthree\r\nfour\r\nfive");
        emu.scroll(ScrollCommand::Top);
        let before = emu.snapshot(true).unwrap().scrollbar.offset;
        let result = emu.recent_text(3, 1024).unwrap();
        assert!(
            result.text.contains("three") && result.text.contains("five"),
            "{result:?}"
        );
        assert!(!result.text.contains("one"));
        assert_eq!(result.rows, 3);
        assert!(!result.truncated);
        assert_eq!(emu.snapshot(true).unwrap().scrollbar.offset, before);
    }
    #[test]
    fn buffer_limit_truncates_older_rows_and_rejects_oversized_last_row() {
        let mut emu = terminal();
        emu.feed_bytes(b"abcdefgh\r\nijklmnop\r\nqrstuvwx");
        let result = emu.recent_text(3, 10).unwrap();
        assert!(result.truncated);
        assert!(result.text.len() <= 10);
        assert!(result.text.contains("qrstuvwx"));
        assert!(matches!(
            emu.recent_text(3, 3),
            Err(VtEngineError::RecentRowTooLarge)
        ));
    }
    #[test]
    fn alternate_screen_is_isolated_from_normal_history() {
        let mut emu = terminal();
        emu.feed_bytes(b"normal secret\x1b[?1049h\x1b[Halt screen");
        let recent = emu.recent_text(20, 1024).unwrap();
        assert!(recent.text.contains("alt screen"), "{recent:?}");
        assert!(!recent.text.contains("normal secret"));
        emu.feed_bytes(b"\x1b[?1049l");
        assert!(
            emu.recent_text(20, 1024)
                .unwrap()
                .text
                .contains("normal secret")
        );
    }
}
