//! Bounded, incremental literal search across the active Alacritty grid.
use super::AlacrittyCore;
use crate::{Result, VtEngineError, VtSearchMatch, VtSearchState};
use alacritty_terminal::{
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point},
    term::cell::Flags,
};
use std::{collections::VecDeque, sync::Arc};

const CELLS_PER_TICK: usize = 4096;
const MAX_MATCHES: usize = 100_000;
const MAX_QUERY_CHARS: usize = 4096;

pub(super) struct SearchWorker {
    query: Arc<str>,
    needle: Vec<char>,
    prefix: Vec<usize>,
    matched: usize,
    positions: VecDeque<(Point, u16)>,
    next_line: i32,
    next_col: usize,
    matches: Vec<(Point, Point)>,
    selected: Option<usize>,
    pending: bool,
    failed: bool,
}

impl SearchWorker {
    pub(super) fn restart(&mut self, history: usize) {
        self.next_line = -(history as i32);
        self.next_col = 0;
        self.matches.clear();
        self.positions.clear();
        self.matched = 0;
        self.selected = None;
        self.pending = true;
        self.failed = false;
    }
}

impl AlacrittyCore {
    /// Begin literal Unicode-lowercase search across active retained content.
    pub fn set_search(&mut self, query: &str) -> Result<()> {
        if query.is_empty() {
            self.search = None;
            return Ok(());
        }
        if query.chars().count() > MAX_QUERY_CHARS || query.contains(['\r', '\n']) {
            return Err(VtEngineError::InvalidSearch);
        }
        if self
            .search
            .as_ref()
            .is_some_and(|s| s.query.as_ref() == query)
        {
            return Ok(());
        }
        let needle: Vec<_> = query.chars().flat_map(char::to_lowercase).collect();
        if needle.len() > MAX_QUERY_CHARS {
            return Err(VtEngineError::InvalidSearch);
        }
        let mut prefix = vec![0; needle.len()];
        let mut j = 0;
        for i in 1..needle.len() {
            while j > 0 && needle[i] != needle[j] {
                j = prefix[j - 1];
            }
            if needle[i] == needle[j] {
                j += 1;
            }
            prefix[i] = j;
        }
        let mut search = SearchWorker {
            query: Arc::from(query),
            needle,
            prefix,
            matched: 0,
            positions: VecDeque::new(),
            next_line: 0,
            next_col: 0,
            matches: Vec::new(),
            selected: None,
            pending: true,
            failed: false,
        };
        search.restart(self.terminal.lock().grid().history_size());
        self.search = Some(search);
        Ok(())
    }

    /// Scan at most a bounded number of cells each call; restart after grid changes.
    pub fn advance_search(&mut self, terminal_changed: bool) -> bool {
        let Some(s) = self.search.as_mut() else {
            return false;
        };
        if terminal_changed {
            s.restart(self.terminal.lock().grid().history_size());
        }
        if !s.pending {
            return terminal_changed;
        }
        // Scope the guard: `scroll_to_selected_search` below locks on its own.
        let bottom;
        {
            let term = self.terminal.lock();
            let grid = term.grid();
            let columns = grid.columns();
            bottom = grid.screen_lines() as i32 - 1;
            let mut visited = 0;
            while visited < CELLS_PER_TICK && s.next_line <= bottom {
                let p = Point::new(Line(s.next_line), Column(s.next_col));
                let cell = &grid[p];
                let combining = cell.zerowidth().map_or(0, |extra| extra.len());
                if combining > CELLS_PER_TICK {
                    s.failed = true;
                    s.pending = false;
                    return true;
                }
                visited = visited.saturating_add(combining);
                if !cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    let width = if cell.flags.contains(Flags::WIDE_CHAR) {
                        2
                    } else {
                        1
                    };
                    for c in std::iter::once(cell.c)
                        .chain(cell.zerowidth().into_iter().flatten().copied())
                        .flat_map(char::to_lowercase)
                    {
                        s.positions.push_back((p, width));
                        if s.positions.len() > s.needle.len() {
                            s.positions.pop_front();
                        }
                        while s.matched > 0 && s.needle[s.matched] != c {
                            s.matched = s.prefix[s.matched - 1];
                        }
                        if s.needle[s.matched] == c {
                            s.matched += 1;
                        }
                        if s.matched == s.needle.len() {
                            let start = s.positions.front().unwrap().0;
                            if s.matches.len() == MAX_MATCHES {
                                s.failed = true;
                                s.pending = false;
                                return true;
                            }
                            s.matches.push((start, p));
                            s.matched = 0;
                            s.positions.clear();
                        }
                    }
                }
                visited += 1;
                s.next_col += 1;
                if s.next_col == columns {
                    if !cell.flags.contains(Flags::WRAPLINE) {
                        s.matched = 0;
                        s.positions.clear();
                    }
                    s.next_line += 1;
                    s.next_col = 0;
                }
            }
        }
        if s.next_line > bottom {
            s.pending = false;
            s.matches.reverse();
            if !s.matches.is_empty() {
                s.selected = Some(0);
            }
            self.scroll_to_selected_search();
        }
        true
    }

    /// Navigate retained matches, ordered newest to oldest, with wraparound.
    pub fn navigate_search(&mut self, older: bool) -> Result<()> {
        let Some(s) = self.search.as_mut() else {
            return Ok(());
        };
        if s.pending || s.matches.is_empty() {
            return Ok(());
        }
        let current = s.selected.unwrap_or(0);
        s.selected = Some(if older {
            (current + 1) % s.matches.len()
        } else {
            (current + s.matches.len() - 1) % s.matches.len()
        });
        self.scroll_to_selected_search();
        Ok(())
    }

    fn scroll_to_selected_search(&mut self) {
        let Some(s) = &self.search else {
            return;
        };
        let Some(index) = s.selected else {
            return;
        };
        let desired = (-s.matches[index].0.line.0).max(0);
        let mut term = self.terminal.lock();
        let current = term.grid().display_offset() as i32;
        term.scroll_display(Scroll::Delta(desired - current));
    }

    pub(super) fn search_frame(&self) -> VtSearchState {
        let Some(s) = &self.search else {
            return VtSearchState::default();
        };
        let mut frame = VtSearchState {
            query: s.query.clone(),
            total: s.matches.len(),
            selected: s.selected,
            pending: s.pending,
            failed: s.failed,
            ..VtSearchState::default()
        };
        let term = self.terminal.lock();
        let grid = term.grid();
        let offset = grid.display_offset() as i32;
        for (index, &(start, end)) in s.matches.iter().enumerate() {
            let first = (start.line.0 + offset).max(0);
            let last = (end.line.0 + offset).min(i32::from(self.size.rows) - 1);
            for row in first..=last {
                let line = row - offset;
                let from = if line == start.line.0 {
                    start.column.0 as u16
                } else {
                    0
                };
                let to = if line == end.line.0 {
                    let c = &grid[end];
                    let width = if c.flags.contains(Flags::WIDE_CHAR) {
                        2
                    } else {
                        1
                    };
                    (end.column.0 as u16)
                        .saturating_add(width)
                        .min(self.size.cols)
                } else {
                    self.size.cols
                };
                if from < to {
                    let span = VtSearchMatch {
                        row: row as u16,
                        start_col: from,
                        end_col: to,
                    };
                    frame.visible.push(span);
                    if s.selected == Some(index) {
                        frame.active.push(span);
                    }
                }
            }
        }
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TerminalGridSize;

    fn finish(vt: &mut AlacrittyCore, changed: bool) -> std::sync::Arc<crate::TerminalSnapshot> {
        vt.advance_search(changed);
        for _ in 0..2000 {
            let snap = vt.snapshot();
            if !snap.search.pending {
                return snap;
            }
            vt.advance_search(false);
        }
        panic!("search did not finish");
    }

    #[test]
    fn retained_search_finds_wrapped_wide_text_and_navigates() {
        let size = TerminalGridSize {
            cols: 8,
            rows: 3,
            ..Default::default()
        };
        let mut vt = AlacrittyCore::new(size, 100).unwrap();
        vt.feed("abc猫XYZ123456789xyz\r\ntarget\r\nlast\r\nmore".as_bytes());
        vt.set_search("xyz123").unwrap();
        let frame = finish(&mut vt, false);
        assert_eq!(frame.search.total, 1);
        assert_eq!(frame.search.selected, Some(0));
        assert_eq!(frame.scrollbar.offset, 0);
        assert_eq!(
            frame.search.active,
            vec![
                VtSearchMatch {
                    row: 0,
                    start_col: 5,
                    end_col: 8
                },
                VtSearchMatch {
                    row: 1,
                    start_col: 0,
                    end_col: 3
                }
            ]
        );
        vt.set_search("猫").unwrap();
        let frame = finish(&mut vt, false);
        assert_eq!(
            frame.search.active,
            vec![VtSearchMatch {
                row: 0,
                start_col: 3,
                end_col: 5
            }]
        );
        vt.set_search("").unwrap();
        assert_eq!(vt.snapshot().search.total, 0);
    }

    #[test]
    fn unicode_lowercase_expansion_maps_to_original_cells() {
        let mut vt = AlacrittyCore::new(TerminalGridSize::default(), 10).unwrap();
        vt.feed("İ猫BETA ΟΣ".as_bytes());
        for (query, start, end) in [("i\u{307}", 0, 1), ("猫b", 1, 4), ("ος", 8, 10)] {
            // Per-character lowercase yields σ rather than context-sensitive final ς.
            let query = if query == "ος" { "οσ" } else { query };
            vt.set_search(query).unwrap();
            let frame = finish(&mut vt, false);
            assert_eq!(frame.search.total, 1, "{query}");
            assert_eq!(
                frame.search.active,
                vec![VtSearchMatch {
                    row: 0,
                    start_col: start,
                    end_col: end
                }]
            );
        }
        assert!(matches!(
            vt.set_search(&"İ".repeat(3000)),
            Err(VtEngineError::InvalidSearch)
        ));
    }

    #[test]
    fn search_tracks_history_updates_eviction_and_alternate_screen() {
        let size = TerminalGridSize {
            cols: 20,
            rows: 2,
            ..Default::default()
        };
        let mut vt = AlacrittyCore::new(size, 4).unwrap();
        vt.feed(b"alpha\r\nbeta\r\nalpha\r\nlast");
        vt.set_search("ALPHA").unwrap();
        let f = finish(&mut vt, false);
        assert_eq!(f.search.total, 2);
        vt.navigate_search(true).unwrap();
        assert_eq!(vt.snapshot().search.selected, Some(1));
        vt.navigate_search(true).unwrap();
        assert_eq!(vt.snapshot().search.selected, Some(0));
        vt.feed(b"\x1b[?1049halpha");
        assert_eq!(finish(&mut vt, true).search.total, 1);
        vt.feed(b"\x1b[?1049l");
        assert_eq!(finish(&mut vt, true).search.total, 2);
        for _ in 0..20 {
            vt.feed(b"\r\nmore content");
        }
        assert_eq!(finish(&mut vt, true).search.total, 0);
    }

    #[test]
    fn long_history_is_incremental_and_query_is_bounded() {
        let mut vt = AlacrittyCore::new(
            TerminalGridSize {
                cols: 40,
                rows: 3,
                ..Default::default()
            },
            500,
        )
        .unwrap();
        for _ in 0..300 {
            vt.feed(b"needle\r\n");
        }
        vt.set_search("needle").unwrap();
        vt.advance_search(false);
        assert!(vt.snapshot().search.pending);
        assert_eq!(finish(&mut vt, false).search.total, 300);
        assert!(matches!(
            vt.set_search(&"x".repeat(MAX_QUERY_CHARS + 1)),
            Err(VtEngineError::InvalidSearch)
        ));
    }
}
