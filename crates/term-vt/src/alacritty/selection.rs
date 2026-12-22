//! Viewport selection conversion using Alacritty's grid and selection machinery.
use super::AlacrittyCore;
use crate::{Result, VtEngineError, normalize_selection};
use alacritty_terminal::{
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    term::cell::{Flags, LineLength},
};

impl AlacrittyCore {
    /// Copy a visible viewport range. Coordinates are inclusive, including in scrollback.
    pub fn format_selection(
        &mut self,
        start: (u16, u16),
        end: (u16, u16),
        rectangular: bool,
    ) -> Result<String> {
        if [start, end]
            .iter()
            .any(|&(col, row)| col >= self.size.cols || row >= self.size.rows)
        {
            return Err(VtEngineError::InvalidSelection);
        }
        let ((mut x0, y0), (mut x1, y1)) = normalize_selection(start, end);
        if rectangular && x0 > x1 {
            std::mem::swap(&mut x0, &mut x1);
        }
        let offset = self.terminal.lock().grid().display_offset() as i32;
        let point = |x, y| Point::new(Line(i32::from(y) - offset), Column(usize::from(x)));
        if rectangular {
            let term = self.terminal.lock();
            let grid = term.grid();
            let mut result = String::new();
            for y in y0..=y1 {
                let line = Line(i32::from(y) - offset);
                let part = term.bounds_to_string(point(x0, y), point(x1, y));
                result.push_str(part.trim_end_matches(' '));
                if y < y1
                    && !grid[Point::new(line, Column(usize::from(self.size.cols) - 1))]
                        .flags
                        .contains(Flags::WRAPLINE)
                {
                    result.push('\n');
                }
            }
            if grid[Line(i32::from(y1) - offset)].line_length().0 <= usize::from(x0) {
                return Ok(result.trim_end_matches('\n').to_owned());
            }
            return Ok(result);
        }
        let mut selection = Selection::new(SelectionType::Simple, point(x0, y0), Side::Left);
        selection.update(point(x1, y1), Side::Right);
        let mut term = self.terminal.lock();
        let original = term.selection.replace(selection);
        let result = term.selection_to_string().unwrap_or_default();
        term.selection = original;
        Ok(result.trim_end_matches(' ').to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TerminalGridSize;
    use alacritty_terminal::grid::Scroll;

    #[test]
    fn selection_reads_scrolled_viewport_and_restores_existing_selection() {
        let size = TerminalGridSize {
            cols: 10,
            rows: 2,
            ..Default::default()
        };
        let mut vt = AlacrittyCore::new(size, 100).unwrap();
        vt.feed(b"first\r\nsecond\r\nthird");
        vt.scroll(Scroll::Top);
        let original = Selection::new(
            SelectionType::Simple,
            Point::new(Line(0), Column(0)),
            Side::Left,
        );
        {
            let mut term = vt.terminal.lock();
            term.selection = Some(original.clone());
        }
        assert_eq!(vt.format_selection((0, 0), (4, 0), false).unwrap(), "first");
        assert_eq!(vt.terminal.lock().selection, Some(original));
    }
}
