//! Plain-text access to the active Alacritty screen and scrollback.
use super::AlacrittyCore;
use crate::{Result, VtEngineError};
use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Line, Point},
    term::cell::Flags,
};

impl AlacrittyCore {
    /// Capture one logical line, including soft-wrapped fragments outside the viewport.
    pub fn viewport_logical_line(&self, row: u16) -> Result<String> {
        if row >= self.size.rows {
            return Err(VtEngineError::InvalidViewportRow);
        }
        let term = self.terminal.lock();
        let grid = term.grid();
        let mut first = i32::from(row) - grid.display_offset() as i32;
        let mut last = first;
        let history_top = -(grid.history_size() as i32);
        let bottom = i32::from(self.size.rows) - 1;
        let last_col = Column(usize::from(self.size.cols) - 1);
        let wrapped = |line| {
            grid[Point::new(Line(line), last_col)]
                .flags
                .contains(Flags::WRAPLINE)
        };
        while first > history_top && wrapped(first - 1) {
            first -= 1;
        }
        while last < bottom && wrapped(last) {
            last += 1;
        }
        Ok(term.bounds_to_string(
            Point::new(Line(first), Column(0)),
            Point::new(Line(last), last_col),
        ))
    }

    /// Export the active screen and its retained scrollback without changing the viewport.
    pub fn retained_text(&self) -> String {
        let term = self.terminal.lock();
        let grid = term.grid();
        let top = -(grid.history_size() as i32);
        let bottom = grid.screen_lines() as i32 - 1;
        let right = Column(grid.columns() - 1);
        term.bounds_to_string(
            Point::new(Line(top), Column(0)),
            Point::new(Line(bottom), right),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TerminalGridSize;
    use alacritty_terminal::grid::Scroll;

    #[test]
    fn retained_text_uses_active_screen_without_moving_viewport() {
        let size = TerminalGridSize {
            cols: 20,
            rows: 2,
            ..Default::default()
        };
        let mut vt = AlacrittyCore::new(size, 100).unwrap();
        vt.feed(b"normal secret\r\nsecond\r\nthird");
        vt.scroll(Scroll::Top);
        let offset = vt.term_handle().lock().grid().display_offset();
        assert!(vt.retained_text().contains("normal secret"));
        assert_eq!(vt.term_handle().lock().grid().display_offset(), offset);
        vt.feed(b"\x1b[?1049h\x1b[Halt screen");
        let text = vt.retained_text();
        assert!(text.contains("alt screen"));
        assert!(!text.contains("normal secret"));
    }

    #[test]
    fn absolute_selection_spans_history_and_screen() {
        let size = TerminalGridSize {
            cols: 10,
            rows: 2,
            ..Default::default()
        };
        let mut vt = AlacrittyCore::new(size, 100).unwrap();
        vt.feed(b"alpha\r\nbeta\r\ngamma\r\ndelta");
        let snap = vt.snapshot();
        assert_eq!(snap.scrollbar.offset, 2, "two lines of history");
        let term = vt.term_handle();
        // Rows 0..=3 are the four fed lines: two history lines then the screen.
        let text = extract_abs_selection(&term, (0, 0), (4, 3)).expect("uncontended lock");
        assert_eq!(text, "alpha\nbeta\ngamma\ndelta");
        // Reversed endpoints normalize, and a partial first row starts mid-line.
        let partial = extract_abs_selection(&term, (2, 3), (1, 0)).unwrap();
        assert_eq!(partial, "lpha\nbeta\ngamma\ndel");
    }
}

/// Extract the text of an absolute scrollback selection from the live grid.
///
/// `start`/`end` are `(column, row)` where `row` is measured from the oldest
/// retained scrollback line — the same coordinate as
/// `TerminalSnapshot::scrollbar.offset + viewport_row`. Endpoints are clamped
/// to the live grid and normalized. Returns `None` when the terminal lock is
/// contended, so a per-frame caller never blocks the painter.
#[must_use]
pub fn extract_abs_selection(
    term: &crate::SharedTerm,
    start: (u16, i32),
    end: (u16, i32),
) -> Option<String> {
    let guard = term.try_lock_unfair()?;
    let grid = guard.grid();
    let last_col = grid.columns().saturating_sub(1) as u16;
    let last_row = grid.total_lines().saturating_sub(1) as i32;
    let clamp = |(col, row): (u16, i32)| (col.min(last_col), row.clamp(0, last_row));
    let a = clamp(start);
    let b = clamp(end);
    let ((c0, r0), (c1, r1)) = if (a.1, a.0) <= (b.1, b.0) {
        (a, b)
    } else {
        (b, a)
    };
    let history = grid.history_size() as i32;
    let line = |row: i32| Line(row - history);
    Some(guard.bounds_to_string(
        Point::new(line(r0), Column(usize::from(c0))),
        Point::new(line(r1), Column(usize::from(c1))),
    ))
}

impl AlacrittyCore {
    /// Capture the newest physical rows, enforcing a strict output byte budget.
    pub fn recent_text(&self, rows: usize, max_bytes: usize) -> Result<crate::RecentText> {
        if rows == 0 || rows > 2_000 || max_bytes == 0 || max_bytes > 48 * 1024 {
            return Err(VtEngineError::InvalidRecentRequest);
        }
        let term = self.terminal.lock();
        let grid = term.grid();
        let wanted = rows.min(grid.total_lines());
        let mut output = Vec::new();
        let mut used = 0usize;
        for index in 0..wanted {
            let line = Line(grid.screen_lines() as i32 - 1 - index as i32);
            let mut row = String::new();
            let mut too_large = false;
            for col in 0..grid.columns() {
                let cell = &grid[Point::new(line, Column(col))];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                for ch in
                    std::iter::once(cell.c).chain(cell.zerowidth().into_iter().flatten().copied())
                {
                    if row.len().saturating_add(ch.len_utf8())
                        > max_bytes + usize::from(self.size.cols)
                    {
                        too_large = true;
                        break;
                    }
                    row.push(ch);
                }
                if too_large {
                    break;
                }
            }
            let row = row.trim_end_matches(' ').to_owned();
            let new_size = used
                .saturating_add(row.len())
                .saturating_add(usize::from(!output.is_empty()));
            if too_large || new_size > max_bytes {
                break;
            }
            used = new_size;
            output.push(row);
        }
        if output.is_empty() {
            return Err(VtEngineError::RecentRowTooLarge);
        }
        output.reverse();
        Ok(crate::RecentText {
            rows: output.len(),
            truncated: output.len() < wanted,
            text: output.join("\n").trim_end_matches('\n').to_owned(),
        })
    }
}

#[cfg(test)]
mod clear_tests {
    use super::*;
    use crate::TerminalGridSize;
    use alacritty_terminal::grid::Scroll;

    #[test]
    fn clear_history_preserves_both_screens_and_fragmented_parser() {
        let size = TerminalGridSize {
            cols: 20,
            rows: 2,
            ..Default::default()
        };
        let mut vt = AlacrittyCore::new(size, 100).unwrap();
        vt.feed(b"OLD\r\nPRIMARY\r\nLAST\x1b[?1049hALT");
        vt.feed(b"\x1b[31");
        vt.clear_scrollback();
        assert!(vt.snapshot().rows.iter().any(|r| r.text.contains("ALT")));
        vt.feed(b"m!\x1b[?1049l");
        let text = vt.retained_text();
        assert!(!text.contains("OLD"), "{text}");
        assert!(text.contains("PRIMARY") && text.contains("LAST"), "{text}");
        vt.feed(b"\r\nFUTURE\r\nNEXT");
        vt.scroll(Scroll::Top);
        assert!(vt.term_handle().lock().grid().history_size() > 0);
    }
}

impl AlacrittyCore {
    /// Export styled primary-screen content without mutating the live parser.
    pub fn retained_ansi(&self) -> Result<String> {
        use alacritty_terminal::{
            term::cell::Cell,
            vte::ansi::{Color, NamedColor},
        };
        use std::fmt::Write;
        const MAX_EXPORT: usize = 64 * 1024 * 1024;
        let term = self.terminal.lock();
        let grid = term.primary_grid();
        let mut out = String::new();
        let mut previous: Option<(Color, Color, Flags, Option<Color>)> = None;
        let mut link: Option<String> = None;
        for line in -(grid.history_size() as i32)..grid.screen_lines() as i32 {
            let last = (0..grid.columns()).rev().find(|&col| {
                let c = &grid[Point::new(Line(line), Column(col))];
                c != &Cell::default()
            });
            if let Some(last) = last {
                for col in 0..=last {
                    let cell = &grid[Point::new(Line(line), Column(col))];
                    if cell
                        .flags
                        .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                    {
                        continue;
                    }
                    let uri = cell
                        .hyperlink()
                        .map(|h| h.uri().to_owned())
                        .filter(|s| !s.chars().any(char::is_control));
                    if uri != link {
                        if link.is_some() {
                            out.push_str("\x1b]8;;\x1b\\");
                        }
                        if let Some(uri) = &uri {
                            write!(out, "\x1b]8;;{uri}\x1b\\").unwrap();
                        }
                        link = uri;
                    }
                    let flags = cell.flags
                        - (Flags::WRAPLINE
                            | Flags::WIDE_CHAR
                            | Flags::WIDE_CHAR_SPACER
                            | Flags::LEADING_WIDE_CHAR_SPACER);
                    let style = (cell.fg, cell.bg, flags, cell.underline_color());
                    if previous != Some(style) {
                        out.push_str("\x1b[0");
                        for (flag, code) in [
                            (Flags::BOLD, "1"),
                            (Flags::DIM, "2"),
                            (Flags::ITALIC, "3"),
                            (Flags::INVERSE, "7"),
                            (Flags::HIDDEN, "8"),
                            (Flags::STRIKEOUT, "9"),
                            (Flags::UNDERLINE, "4"),
                            (Flags::DOUBLE_UNDERLINE, "4:2"),
                            (Flags::UNDERCURL, "4:3"),
                            (Flags::DOTTED_UNDERLINE, "4:4"),
                            (Flags::DASHED_UNDERLINE, "4:5"),
                        ] {
                            if flags.contains(flag) {
                                write!(out, ";{code}").unwrap();
                            }
                        }
                        fn color(
                            out: &mut String,
                            color: Color,
                            channel: u8,
                            default: NamedColor,
                        ) -> Result<()> {
                            match color {
                                Color::Named(n) if n == default => {}
                                Color::Named(n) if (n as usize) < 16 => {
                                    write!(out, ";{channel};5;{}", n as u8).unwrap()
                                }
                                Color::Named(_) => return Err(VtEngineError::UnsupportedOperation),
                                Color::Indexed(n) => write!(out, ";{channel};5;{n}").unwrap(),
                                Color::Spec(c) => {
                                    write!(out, ";{channel};2;{};{};{}", c.r, c.g, c.b).unwrap()
                                }
                            }
                            Ok(())
                        }
                        color(&mut out, cell.fg, 38, NamedColor::Foreground)?;
                        color(&mut out, cell.bg, 48, NamedColor::Background)?;
                        if let Some(underline) = cell.underline_color() {
                            color(&mut out, underline, 58, NamedColor::Foreground)?;
                        }
                        out.push('m');
                        previous = Some(style);
                    }
                    if !cell.c.is_control() {
                        out.push(cell.c);
                    }
                    if let Some(chars) = cell.zerowidth() {
                        out.extend(chars.iter().copied().filter(|c| !c.is_control()));
                    }
                    if out.len() > MAX_EXPORT {
                        return Err(VtEngineError::UnsupportedOperation);
                    }
                }
            }
            if line < grid.screen_lines() as i32 - 1
                && !grid[Point::new(Line(line), Column(grid.columns() - 1))]
                    .flags
                    .contains(Flags::WRAPLINE)
            {
                out.push_str("\r\n");
            }
        }
        if link.is_some() {
            out.push_str("\x1b]8;;\x1b\\");
        }
        out.push_str("\x1b[0m");
        Ok(out)
    }
}

#[cfg(test)]
mod ansi_tests {
    use super::*;
    use crate::TerminalGridSize;
    #[test]
    fn exports_primary_styling_and_links_without_changing_parser() {
        let mut vt = AlacrittyCore::new(TerminalGridSize::default(), 100).unwrap();
        vt.feed(b"\x1b]2;secret\x07\x1b[1;38;2;255;170;92mRED\x1b[0m \x1b]8;;https://example.test/\x1b\\link\x1b]8;;\x1b\\\x1b[31");
        let ansi = vt.retained_ansi().unwrap();
        assert!(ansi.contains("38;2;255;170;92mRED"));
        assert!(ansi.contains("\x1b]8;;https://example.test/"));
        assert!(!ansi.contains("secret"));
        vt.feed(b"mX");
        assert!(vt.retained_text().contains("linkX"));
        let mut replay = AlacrittyCore::new(TerminalGridSize::default(), 100).unwrap();
        replay.feed(ansi.as_bytes());
        assert!(replay.retained_text().contains("RED link"));
        vt.feed(b"\x1b[?1049hALT");
        let primary = vt.retained_ansi().unwrap();
        assert!(primary.contains("RED"));
        assert!(!primary.contains("ALT"));
        assert!(vt.retained_text().contains("ALT"));
    }
}

#[cfg(test)]
mod screen_compat_tests {
    use super::*;
    use crate::TerminalGridSize;
    use alacritty_terminal::{grid::Scroll, term::TermMode};

    #[test]
    fn erase_screen_in_place_keeps_existing_history_but_not_erased_screen() {
        let mut vt = AlacrittyCore::new(
            TerminalGridSize {
                cols: 20,
                rows: 2,
                ..Default::default()
            },
            20,
        )
        .unwrap();
        vt.feed(b"history\r\nonscreen\r\nlast");
        vt.feed(b"\x1b[2J\x1b[Hnew");
        let text = vt.retained_text();
        assert!(text.contains("history"), "{text:?}");
        assert!(
            !text.contains("onscreen") && !text.contains("last"),
            "{text:?}"
        );
        vt.feed(b"\x1b[3J\x1b[2J\x1b[Hdone");
        let text = vt.retained_text();
        assert!(
            !text.contains("history") && !text.contains("new"),
            "{text:?}"
        );
        assert!(text.contains("done"));
    }

    #[test]
    fn legacy_alternate_modes_preserve_primary_and_allow_observation_mid_sequence() {
        for mode in [47, 1047, 1049] {
            let mut vt = AlacrittyCore::new(
                TerminalGridSize {
                    cols: 20,
                    rows: 2,
                    ..Default::default()
                },
                20,
            )
            .unwrap();
            vt.feed(b"history\r\nprimary\r\nend");
            vt.scroll(Scroll::Top);
            for byte in format!("\x1b[?{mode}h").bytes() {
                vt.feed(&[byte]);
            }
            assert!(
                vt.term_handle()
                    .lock()
                    .mode()
                    .contains(TermMode::ALT_SCREEN)
            );
            vt.feed(b"\x1b[Halternate\x1b]2;unfinished");
            let snapshot_before = vt.snapshot();
            let ansi = vt.retained_ansi().unwrap();
            assert!(ansi.contains("history") && ansi.contains("primary"));
            assert!(!ansi.contains("alternate"));
            let snapshot_after = vt.snapshot();
            assert_eq!(snapshot_before.rows, snapshot_after.rows);
            assert_eq!(snapshot_before.cursor, snapshot_after.cursor);
            let effects = vt.feed(b"-title\x07");
            assert_eq!(effects.title_changed.as_deref(), Some("unfinished-title"));
            vt.feed(format!("\x1b[?{mode}l").as_bytes());
            assert!(
                !vt.term_handle()
                    .lock()
                    .mode()
                    .contains(TermMode::ALT_SCREEN)
            );
            assert!(vt.retained_text().contains("primary"));
        }
    }

    #[test]
    fn mode_47_retains_alternate_buffer_and_1047_clears_on_exit() {
        let mut vt = AlacrittyCore::new(TerminalGridSize::default(), 10).unwrap();
        vt.feed(b"primary\x1b[?47h\x1b[Halternate\x1b[?47l\x1b[?47h");
        assert!(vt.retained_text().contains("alternate"));
        vt.feed(b"\x1b[?1047l\x1b[?47h");
        assert!(!vt.retained_text().contains("alternate"));
        vt.feed(b"\x1b[?47l");
        assert!(vt.retained_text().contains("primary"));
    }
}
