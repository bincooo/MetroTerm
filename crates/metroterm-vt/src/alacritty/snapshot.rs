//! Convert the Alacritty visible grid into MetroTerm's immutable frame shape.
//!
//! Inline image anchors follow rows during scrolling; full cell reflow is limited.
use super::AlacrittyCore;
use crate::{
    TerminalSnapshot, VtCellAttrs, VtCellMetric, VtCursorShape, VtCursorState, VtModes,
    VtRowSnapshot, VtScrollbar, VtStyleRun, VtUnderline, hash_row,
};
use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Line, Point},
    term::{
        TermMode,
        cell::{Cell, Flags},
        color::Colors,
    },
    vte::ansi::{Color, CursorShape, NamedColor},
};
use chrono::TimeZone;
use metroterm_theme::{ColorRgba, TerminalScheme};
use std::sync::Arc;

impl AlacrittyCore {
    /// Build a fresh frame from the active grid.
    pub fn snapshot(&mut self) -> Arc<TerminalSnapshot> {
        self.revision = self.revision.wrapping_add(1);
        // Everything that borrows the grid is built under a single guard, then
        // the guard is released before `search_frame` acquires its own.
        let (rows, cursor, images, default_fg, default_bg, scrollbar, modes) = {
            let term = self.terminal.lock();
            let content = term.renderable_content();
            let grid = term.grid();
            let offset = content.display_offset;
            let history = grid.history_size();
            let palette = self.scheme.palette_256();
            let mut rows = Vec::with_capacity(usize::from(self.size.rows));
            for viewport_row in 0..usize::from(self.size.rows) {
                let line = viewport_row as i32 - offset as i32;
                let wrapped = grid[Point::new(Line(line), Column(usize::from(self.size.cols) - 1))]
                    .flags
                    .contains(Flags::WRAPLINE);
                let previous_line = line - 1;
                let continuation = previous_line >= -(history as i32)
                    && grid
                        [Point::new(Line(previous_line), Column(usize::from(self.size.cols) - 1))]
                    .flags
                    .contains(Flags::WRAPLINE);
                let mut text = String::new();
                let mut cells = Vec::with_capacity(usize::from(self.size.cols));
                let mut runs: Vec<VtStyleRun> = Vec::new();
                let mut last_link: Option<(String, String, Arc<str>)> = None;
                for col in 0..self.size.cols {
                    let cell = &grid[Point::new(Line(line), Column(usize::from(col)))];
                    let spacer = cell
                        .flags
                        .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
                    let width = if spacer {
                        0
                    } else if cell.flags.contains(Flags::WIDE_CHAR) {
                        2
                    } else {
                        1
                    };
                    let start = text.len();
                    if !spacer {
                        if cell.c == '\u{10EEEE}' {
                            // Kitty Unicode placeholder: the renderer paints the
                            // image for this cell, so emit a blank here instead of
                            // a tofu glyph (and drop its position diacritics).
                            text.push(' ');
                        } else {
                            text.push(if cell.c == '\0' { ' ' } else { cell.c });
                            if let Some(extra) = cell.zerowidth() {
                                text.extend(extra);
                            }
                        }
                    }
                    let end = text.len();
                    let link: Option<Arc<str>> = cell.hyperlink().map(|h| {
                        if let Some((id, uri, cached)) = &last_link {
                            if id == h.id() && uri == h.uri() {
                                return cached.clone();
                            }
                        }
                        let cached: Arc<str> = Arc::from(h.uri());
                        last_link = Some((h.id().to_owned(), h.uri().to_owned(), cached.clone()));
                        cached
                    });
                    cells.push(VtCellMetric {
                        byte_range: start..end,
                        col,
                        width,
                        is_wide_spacer: spacer,
                        hyperlink: link.clone(),
                    });
                    if spacer {
                        continue;
                    }
                    let style = cell_style(
                        cell,
                        content.colors,
                        &palette,
                        &self.scheme,
                        link,
                        start..end,
                        col..col.saturating_add(u16::from(width)),
                    );
                    if let Some(prev) = runs.last_mut().filter(|p| {
                        p.col_range.end == col
                            && p.fg == style.fg
                            && p.bg == style.bg
                            && p.default_colors == style.default_colors
                            && p.attrs == style.attrs
                            && p.underline == style.underline
                            && p.underline_color == style.underline_color
                            && p.hyperlink == style.hyperlink
                    }) {
                        prev.col_range.end = style.col_range.end;
                        prev.byte_range.end = style.byte_range.end;
                    } else {
                        runs.push(style);
                    }
                }
                let content_hash = hash_row(&text, &runs, wrapped, continuation);
                rows.push(Arc::new(VtRowSnapshot {
                    row_id: [line as i64 as u64, content_hash],
                    content_hash,
                    text: Arc::from(text),
                    cells: Arc::from(cells),
                    runs: Arc::from(runs),
                    wrapped,
                    wrap_continuation: continuation,
                    timestamp_hms: grid[Line(line)]
                        .first_output_unix_seconds()
                        .and_then(|seconds| i64::try_from(seconds).ok())
                        .and_then(|seconds| chrono::Local.timestamp_opt(seconds, 0).single())
                        .map_or_else(
                            || Arc::from("--:--:--"),
                            |time| Arc::from(time.format("%H:%M:%S").to_string()),
                        ),
                }));
            }
            let position = content.cursor.point;
            let row = position.line.0 + offset as i32;
            let visible = row >= 0
                && row < i32::from(self.size.rows)
                && content.cursor.shape != CursorShape::Hidden;
            let cursor = VtCursorState {
                col: position.column.0.min(usize::from(self.size.cols - 1)) as u16,
                row: row.clamp(0, i32::from(self.size.rows - 1)) as u16,
                visible,
                blinking: term.cursor_style().blinking,
                password_input: false,
                shape: match content.cursor.shape {
                    CursorShape::Beam => VtCursorShape::Bar,
                    CursorShape::Underline => VtCursorShape::Underline,
                    CursorShape::HollowBlock => VtCursorShape::HollowBlock,
                    _ => VtCursorShape::Block,
                },
                color: resolve_color(
                    Color::Named(NamedColor::Cursor),
                    content.colors,
                    &palette,
                    &self.scheme,
                ),
            };
            let mode = content.mode;
            let images = self.images.visible(grid, self.size);
            let default_fg = resolve_color(
                Color::Named(NamedColor::Foreground),
                content.colors,
                &palette,
                &self.scheme,
            );
            let default_bg = resolve_color(
                Color::Named(NamedColor::Background),
                content.colors,
                &palette,
                &self.scheme,
            );
            let scrollbar = VtScrollbar {
                total_rows: grid.total_lines(),
                offset: history.saturating_sub(offset),
                viewport_rows: usize::from(self.size.rows),
                viewport_active: offset == 0,
                logical_line_offset: history.saturating_sub(offset),
            };
            let modes = VtModes {
                bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
                mouse_reporting: mode.intersects(TermMode::MOUSE_MODE),
                alternate_screen: mode.contains(TermMode::ALT_SCREEN),
                focus_events: mode.contains(TermMode::FOCUS_IN_OUT),
                alt_scroll: mode.contains(TermMode::ALTERNATE_SCROLL),
                at_prompt: self.prompt.at_prompt,
            };
            (
                rows, cursor, images, default_fg, default_bg, scrollbar, modes,
            )
        };
        Arc::new(TerminalSnapshot {
            images: Arc::from(images),
            revision: self.revision,
            size: self.size,
            default_fg,
            default_bg,
            rows: Arc::from(rows),
            cursor,
            scrollbar,
            modes,
            title: self.title.clone(),
            cwd: self.cwd.clone(),
            search: self.search_frame(),
            prompt: self.prompt.clone(),
        })
    }
}

fn resolve_color(
    color: Color,
    colors: &Colors,
    palette: &[ColorRgba; 256],
    scheme: &TerminalScheme,
) -> ColorRgba {
    let (index, fallback) = match color {
        Color::Spec(rgb) => {
            return ColorRgba {
                r: rgb.r,
                g: rgb.g,
                b: rgb.b,
                a: 255,
            };
        }
        Color::Indexed(n) => (usize::from(n), palette[usize::from(n)]),
        Color::Named(name) => {
            let index = name as usize;
            let fallback = match name {
                NamedColor::Foreground
                | NamedColor::BrightForeground
                | NamedColor::DimForeground => scheme.foreground,
                NamedColor::Background => scheme.background,
                NamedColor::Cursor => scheme.cursor,
                _ if index < 256 => palette[index],
                _ => palette[index.saturating_sub(NamedColor::DimBlack as usize).min(7)],
            };
            (index, fallback)
        }
    };
    colors[index].map_or(fallback, |c| ColorRgba {
        r: c.r,
        g: c.g,
        b: c.b,
        a: 255,
    })
}

#[allow(clippy::too_many_arguments)]
fn cell_style(
    cell: &Cell,
    colors: &Colors,
    palette: &[ColorRgba; 256],
    scheme: &TerminalScheme,
    hyperlink: Option<Arc<str>>,
    bytes: std::ops::Range<usize>,
    cols: std::ops::Range<u16>,
) -> VtStyleRun {
    let f = cell.flags;
    let mut attrs = VtCellAttrs::empty();
    for (flag, attr) in [
        (Flags::BOLD, VtCellAttrs::BOLD),
        (Flags::ITALIC, VtCellAttrs::ITALIC),
        (Flags::DIM, VtCellAttrs::FAINT),
        (Flags::INVERSE, VtCellAttrs::INVERSE),
        (Flags::HIDDEN, VtCellAttrs::INVISIBLE),
        (Flags::STRIKEOUT, VtCellAttrs::STRIKETHROUGH),
    ] {
        if f.contains(flag) {
            attrs.insert(attr);
        }
    }
    // Classic shell SGR 1;30–37 uses the corresponding bright ANSI foreground.
    // Preserve indexed, truecolor, background and default foreground values.
    let foreground = match cell.fg {
        Color::Named(name) if f.contains(Flags::BOLD) && (name as usize) < 8 => {
            Color::Indexed(name as u8 + 8)
        }
        color => color,
    };
    let mut fg = resolve_color(foreground, colors, palette, scheme);
    let mut bg = (cell.bg != Color::Named(NamedColor::Background))
        .then(|| resolve_color(cell.bg, colors, palette, scheme));
    if f.contains(Flags::INVERSE) {
        let old_fg = fg;
        fg = bg.unwrap_or(resolve_color(
            Color::Named(NamedColor::Background),
            colors,
            palette,
            scheme,
        ));
        bg = Some(old_fg);
    }
    if f.contains(Flags::DIM) {
        fg = fg.with_alpha(168);
    }
    let default_colors = cell.fg == Color::Named(NamedColor::Foreground)
        && bg.is_none()
        && !attrs.intersects(VtCellAttrs::INVERSE | VtCellAttrs::FAINT | VtCellAttrs::INVISIBLE);
    let underline = if f.contains(Flags::DOUBLE_UNDERLINE) {
        VtUnderline::Double
    } else if f.contains(Flags::UNDERCURL) {
        VtUnderline::Curly
    } else if f.contains(Flags::DOTTED_UNDERLINE) {
        VtUnderline::Dotted
    } else if f.contains(Flags::DASHED_UNDERLINE) {
        VtUnderline::Dashed
    } else if f.contains(Flags::UNDERLINE) {
        VtUnderline::Single
    } else {
        VtUnderline::None
    };
    VtStyleRun {
        byte_range: bytes,
        col_range: cols,
        fg,
        bg,
        default_colors,
        underline_color: cell
            .underline_color()
            .map(|color| resolve_color(color, colors, palette, scheme)),
        attrs,
        underline,
        hyperlink,
    }
}
