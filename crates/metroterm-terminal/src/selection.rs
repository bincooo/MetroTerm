//! A frozen selection mapped from retained-buffer rows into the current viewport.
//!
//! Buffer-relative indexes are valid only while grid size, screen and history
//! length stay unchanged. We additionally verify every selected source row that
//! becomes visible; changed content must never silently turn into a different copy.
use metroterm_vt::TerminalSnapshot;
use std::sync::Arc;

type Point = (u16, u16); // column, viewport row

pub(super) struct FrozenSelection {
    source: Arc<TerminalSnapshot>,
    start: Point,
    end: Point,
    all: bool,
}

impl FrozenSelection {
    pub fn new(source: Arc<TerminalSnapshot>, a: Point, b: Point, all: bool) -> Self {
        let (start, end) = if (a.1, a.0) <= (b.1, b.0) {
            (a, b)
        } else {
            (b, a)
        };
        Self {
            source,
            start,
            end,
            all,
        }
    }

    pub fn text(&self) -> String {
        self.source.extract_viewport_selection(self.start, self.end)
    }

    /// The overlap uses content hashes as well as row identity; a changed selected
    /// row invalidates the selection instead of highlighting or copying new text.
    pub fn valid_for(&self, target: &TerminalSnapshot) -> bool {
        if self.source.size != target.size
            || self.source.modes.alternate_screen != target.modes.alternate_screen
            || self.source.scrollbar.total_rows != target.scrollbar.total_rows
        {
            return false;
        }
        let source_top = self.source.scrollbar.offset;
        let (first, last) = if self.all {
            (0, self.source.rows.len().saturating_sub(1))
        } else {
            (usize::from(self.start.1), usize::from(self.end.1))
        };
        (first..=last).all(|row| {
            let abs = source_top.saturating_add(row);
            let Some(target_row) = abs.checked_sub(target.scrollbar.offset) else {
                return true;
            };
            let Some(actual) = target.rows.get(target_row) else {
                return true;
            };
            self.source.rows.get(row).is_some_and(|expected| {
                expected.row_id == actual.row_id && expected.content_hash == actual.content_hash
            })
        })
    }

    /// Inclusive cell endpoints clipped to the current viewport. No rectangle is
    /// returned when a normal selection is entirely off-screen.
    pub fn visible(&self, target: &TerminalSnapshot) -> Option<(Point, Point)> {
        if target.rows.is_empty() || target.size.cols == 0 {
            return None;
        }
        if self.all {
            return Some((
                (0, 0),
                (target.size.cols - 1, (target.rows.len() - 1) as u16),
            ));
        }
        let top = target.scrollbar.offset;
        let bottom = top.saturating_add(target.rows.len() - 1);
        let start = self
            .source
            .scrollbar
            .offset
            .saturating_add(usize::from(self.start.1));
        let end = self
            .source
            .scrollbar
            .offset
            .saturating_add(usize::from(self.end.1));
        if end < top || start > bottom {
            return None;
        }
        let first = start.max(top);
        let last = end.min(bottom);
        Some((
            (
                if first == start { self.start.0 } else { 0 },
                (first - top) as u16,
            ),
            (
                if last == end {
                    self.end.0
                } else {
                    target.size.cols - 1
                },
                (last - top) as u16,
            ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use metroterm_theme::TerminalScheme;
    use metroterm_vt::{ScrollCommand, TerminalEmulator, TerminalGridSize};

    fn emulator() -> TerminalEmulator {
        let mut terminal = TerminalEmulator::new(
            TerminalGridSize {
                cols: 20,
                rows: 5,
                cell_width_px: 8,
                cell_height_px: 16,
            },
            TerminalScheme::dark(),
            100,
        )
        .unwrap();
        for n in 0..20 {
            terminal.feed_bytes(format!("row-{n:02}\r\n").as_bytes());
        }
        terminal
    }

    #[test]
    fn scrolling_keeps_text_and_maps_visible_and_offscreen_cells() {
        let mut terminal = emulator();
        let first = terminal.snapshot(true).unwrap();
        let selection = FrozenSelection::new(first.clone(), (2, 1), (4, 3), false);
        let text = selection.text();
        assert_eq!(selection.visible(&first), Some(((2, 1), (4, 3))));
        terminal.scroll(ScrollCommand::Delta(-2));
        let partial = terminal.snapshot(true).unwrap();
        assert!(selection.valid_for(&partial));
        assert_eq!(selection.visible(&partial), Some(((2, 3), (19, 4))));
        terminal.scroll(ScrollCommand::Top);
        let off = terminal.snapshot(true).unwrap();
        assert!(selection.valid_for(&off));
        assert_eq!(selection.visible(&off), None);
        assert_eq!(selection.text(), text);
        terminal.scroll(ScrollCommand::Bottom);
        let returned = terminal.snapshot(true).unwrap();
        assert!(selection.valid_for(&returned));
        assert_eq!(selection.visible(&returned), Some(((2, 1), (4, 3))));
    }

    #[test]
    fn reversed_partial_range_and_changed_grid_are_handled() {
        let mut terminal = emulator();
        terminal.scroll(ScrollCommand::Delta(-3));
        let source = terminal.snapshot(true).unwrap();
        let selection = FrozenSelection::new(source.clone(), (4, 3), (2, 1), false);
        assert_eq!(selection.visible(&source), Some(((2, 1), (4, 3))));
        terminal.scroll(ScrollCommand::Delta(2));
        let partial = terminal.snapshot(true).unwrap();
        assert!(selection.valid_for(&partial));
        assert_eq!(selection.visible(&partial), Some(((0, 0), (4, 1))));
        terminal
            .resize(TerminalGridSize {
                cols: 25,
                rows: 5,
                cell_width_px: 8,
                cell_height_px: 16,
            })
            .unwrap();
        assert!(!selection.valid_for(&terminal.snapshot(true).unwrap()));
    }

    #[test]
    fn full_selection_highlights_each_scrolled_view_and_changes_invalidate() {
        let mut terminal = emulator();
        let first = terminal.snapshot(true).unwrap();
        let full = FrozenSelection::new(first.clone(), (0, 0), (19, 4), true);
        terminal.scroll(ScrollCommand::Top);
        let top = terminal.snapshot(true).unwrap();
        assert!(full.valid_for(&top));
        assert_eq!(full.visible(&top), Some(((0, 0), (19, 4))));
        terminal.scroll(ScrollCommand::Bottom);
        terminal.feed_bytes(b"\x1b[2;1HCHANGED");
        assert!(!full.valid_for(&terminal.snapshot(true).unwrap()));
        terminal.feed_bytes(b"\x1b[?1049h");
        assert!(!full.valid_for(&terminal.snapshot(true).unwrap()));
    }
}
