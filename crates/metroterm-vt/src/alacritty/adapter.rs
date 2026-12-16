//! Session-facing Alacritty terminal adapter.
use super::AlacrittyCore;
use crate::{
    RecentText, Result, ScrollCommand, SharedTerm, TerminalGridSize, TerminalSnapshot,
    VtEngineError, VtKeyInput, VtMouseInput, VtSideEffects,
};
use alacritty_terminal::grid::Scroll;
use metroterm_theme::TerminalScheme;
use std::sync::Arc;

/// Terminal engine owned by the session worker thread.
pub struct TerminalEmulator {
    inner: AlacrittyCore,
    birth: std::time::Instant,
}

impl TerminalEmulator {
    pub fn new(
        size: TerminalGridSize,
        scheme: TerminalScheme,
        max_scrollback: usize,
    ) -> Result<Self> {
        let mut inner = AlacrittyCore::new(size, max_scrollback)?;
        inner.apply_scheme(scheme);
        Ok(Self {
            inner,
            birth: std::time::Instant::now(),
        })
    }

    pub fn feed_bytes(&mut self, bytes: &[u8]) -> VtSideEffects {
        self.inner.feed(bytes)
    }
    /// Poll the Alacritty synchronized-output deadline on the session thread.
    pub fn poll_synchronized_output(&mut self) -> Option<VtSideEffects> {
        self.inner.poll_synchronized_output()
    }
    pub fn is_viewport_active(&self) -> bool {
        self.inner.is_viewport_active()
    }
    /// Clone a handle to the shared terminal state for cross-thread reads.
    #[must_use]
    pub fn term_handle(&self) -> SharedTerm {
        self.inner.term_handle()
    }
    pub fn apply_scheme(&mut self, scheme: TerminalScheme) -> Result<()> {
        self.inner.apply_scheme(scheme);
        Ok(())
    }
    pub fn resize(&mut self, size: TerminalGridSize) -> Result<VtSideEffects> {
        self.inner.resize(size)?;
        Ok(VtSideEffects::default())
    }
    pub fn scroll(&mut self, command: ScrollCommand) {
        let history = self.inner.history_size();
        let current = self.inner.display_offset();
        let scroll = match command {
            ScrollCommand::Top => Scroll::Top,
            ScrollCommand::Bottom => Scroll::Bottom,
            ScrollCommand::Delta(n) => Scroll::Delta(
                n.saturating_neg()
                    .clamp(i32::MIN as isize, i32::MAX as isize) as i32,
            ),
            ScrollCommand::Row(row) => {
                let desired = history.saturating_sub(row.min(history));
                Scroll::Delta(
                    (desired as i64 - current as i64).clamp(i32::MIN as i64, i32::MAX as i64)
                        as i32,
                )
            }
        };
        self.inner.scroll(scroll);
    }
    pub fn clear_scrollback(&mut self) -> Result<()> {
        self.inner.clear_scrollback();
        Ok(())
    }
    pub fn encode_key(&mut self, input: &VtKeyInput) -> Result<Vec<u8>> {
        self.inner.encode_key(input)
    }
    pub fn encode_mouse(&mut self, input: &VtMouseInput) -> Result<Vec<u8>> {
        self.inner.encode_mouse(input)
    }
    pub fn encode_focus(&self, focused: bool) -> &'static [u8] {
        self.inner.encode_focus(focused)
    }
    pub fn encode_paste(&self, text: &str) -> Vec<u8> {
        self.inner.encode_paste(text)
    }
    pub fn format_selection(
        &mut self,
        start: (u16, u16),
        end: (u16, u16),
        rectangular: bool,
    ) -> Result<String> {
        self.inner.format_selection(start, end, rectangular)
    }
    pub fn viewport_logical_line(&self, row: u16) -> Result<String> {
        self.inner.viewport_logical_line(row)
    }
    pub fn retained_text(&self) -> Result<String> {
        Ok(self.inner.retained_text())
    }
    pub fn recent_text(&self, rows: usize, max_bytes: usize) -> Result<RecentText> {
        self.inner.recent_text(rows, max_bytes)
    }
    pub fn retained_ansi(&self) -> Result<String> {
        self.inner.retained_ansi()
    }
    pub fn encode_state_snapshot(&self) -> Result<Vec<u8>> {
        Err(VtEngineError::UnsupportedOperation)
    }
    pub fn snapshot(&mut self, _force: bool) -> Result<Arc<TerminalSnapshot>> {
        Ok(self.inner.snapshot())
    }
    pub fn set_search(&mut self, query: &str) -> Result<()> {
        self.inner.set_search(query)
    }
    pub fn advance_search(&mut self, terminal_changed: bool) -> bool {
        self.inner.advance_search(terminal_changed)
    }
    pub fn navigate_search(&mut self, older: bool) -> Result<()> {
        self.inner.navigate_search(older)
    }
    pub fn advance_animations(&mut self) -> bool {
        let now = self.birth.elapsed().as_millis() as u64;
        self.inner.advance_animations_at(now)
    }

    /// Deterministic tick used by tests on a virtual clock.
    pub fn advance_animations_at(&mut self, now_ms: u64) -> bool {
        self.inner.advance_animations_at(now_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::index::{Column, Line, Point};

    #[test]
    fn term_handle_reads_fed_bytes_from_another_thread() {
        let mut emu =
            TerminalEmulator::new(TerminalGridSize::default(), TerminalScheme::dark(), 1000)
                .unwrap();
        let handle = emu.term_handle();
        emu.feed_bytes(b"abc");
        let seen = std::thread::spawn(move || {
            let term = handle.lock();
            (0..3)
                .map(|col| term.grid()[Point::new(Line(0), Column(col))].c)
                .collect::<String>()
        })
        .join()
        .unwrap();
        assert_eq!(seen, "abc");
    }
}
