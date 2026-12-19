//! Per-frame cell grid built from the shared terminal `Term`.
//!
//! Ported from tty7's `terminal/element.rs` (`RenderCell`, `snapshot_cell`,
//! `build_grid`). Selection, search matches and keyword colouring are supplied
//! by [`RowOverlay`] so the renderer does not depend on metroterm's snapshot or
//! selection internals.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::vte::ansi::{Color, CursorShape, Rgb};
use gpui::Hsla;
use metroterm_vt::SharedTerm;

use super::colors::{PaintColors, dim_fg, resolve};

/// Resting OSC 8 decoration alpha, matching tty7's faint dotted underline.
const HELD_BACK_LINK_ALPHA: f32 = 0.45;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnderlineKind {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

/// One grid cell as the painter sees it.
#[derive(Clone, Debug, Default)]
pub struct RenderCell {
    pub c: char,
    pub marks: Option<Box<[char]>>,
    pub fg: Hsla,
    pub bg: Hsla,
    pub draw_bg: bool,
    pub bold: bool,
    pub italic: bool,
    pub strikeout: bool,
    pub underline: UnderlineKind,
    pub underline_color: Option<Hsla>,
    pub spacer: bool,
    pub selected: bool,
    /// Another visible occurrence of the selected text (drawn beneath the
    /// selection, using the same soft wash as plain search hits).
    pub selection_match: bool,
    pub match_hit: bool,
    pub match_current: bool,
    pub link_hover: bool,
    pub osc8_dots: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorStyle {
    Block,
    HollowBlock,
    Bar,
    Underline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridCursor {
    pub row: usize,
    pub col: usize,
    pub style: CursorStyle,
    pub hidden: bool,
}

/// What the last grid build painted, and the scrollback state it saw.
#[derive(Clone, Debug, Default)]
pub struct GridSnapshot {
    pub cursor: Option<GridCursor>,
    pub display_offset: i32,
    pub history_size: usize,
    pub any_selected: bool,
    pub any_selection_match: bool,
    pub any_match: bool,
    /// Shape of the grid this snapshot was built for. Compared against the
    /// next frame's dimensions so an area-preserving resize (80x24 -> 96x20)
    /// still blocks for a fresh build.
    pub rows: usize,
    pub cols: usize,
}

/// Per-row overlay inputs for one frame.
#[derive(Clone, Debug, Default)]
pub struct RowOverlay {
    pub selected: Vec<bool>,
    /// Other occurrences of the selected text, painted beneath the selection.
    pub selection_match: Vec<bool>,
    pub match_hit: Vec<bool>,
    pub match_current: Vec<bool>,
    pub keyword_fg: Vec<Option<Hsla>>,
    /// Columns whose OSC 8 link is currently hovered.
    pub link_hover: Vec<bool>,
}

/// Build the visible grid from the shared terminal.
///
/// Never waits for the grid lock unless `must_block` is set (first frame or a
/// resize): a frame that cannot take the lock returns `None` and leaves `buf`
/// untouched, so the caller can repaint the previous frame.
#[must_use]
#[allow(clippy::too_many_arguments)] // the frame's inputs are all distinct borrows
pub fn build_grid(
    term: &SharedTerm,
    palette: &[Rgb; 256],
    colors: &PaintColors,
    rows: usize,
    cols: usize,
    overlays: &[RowOverlay],
    _prev: Option<&GridSnapshot>,
    buf: &mut Vec<RenderCell>,
    must_block: bool,
) -> Option<GridSnapshot> {
    if rows == 0 || cols == 0 {
        return None;
    }
    let term = match term.try_lock_unfair() {
        Some(term) => term,
        None if must_block => term.lock(),
        None => return None,
    };

    buf.clear();
    buf.resize(rows * cols, RenderCell::default());

    let content = term.renderable_content();
    let display_offset = content.display_offset as i32;
    let history_size = term.grid().history_size();
    let mut any_selected = false;
    let mut any_selection_match = false;
    let mut any_match = false;

    for cell in content.display_iter {
        let row = cell.point.line.0 + display_offset;
        let col = cell.point.column.0;
        if row < 0 || row as usize >= rows || col >= cols {
            continue;
        }
        let mut rc = snapshot_cell(cell.cell, palette, colors);
        if let Some(overlay) = overlays.get(row as usize) {
            if overlay.selected.get(col).copied().unwrap_or(false) {
                rc.selected = true;
                any_selected = true;
            }
            if overlay.selection_match.get(col).copied().unwrap_or(false) {
                rc.selection_match = true;
                any_selection_match = true;
            }
            if overlay.match_hit.get(col).copied().unwrap_or(false) {
                rc.match_hit = true;
                any_match = true;
            }
            if overlay.match_current.get(col).copied().unwrap_or(false) {
                rc.match_current = true;
                any_match = true;
            }
            if let Some(fg) = overlay.keyword_fg.get(col).and_then(|fg| *fg) {
                rc.fg = fg;
            }
            if overlay.link_hover.get(col).copied().unwrap_or(false) {
                rc.link_hover = true;
            }
        }
        buf[row as usize * cols + col] = rc;
    }

    let cur = content.cursor;
    let cursor_row = cur.point.line.0 + display_offset;
    let cursor_col = cur.point.column.0;
    let cursor = (cursor_row >= 0 && (cursor_row as usize) < rows && cursor_col < cols).then_some(
        GridCursor {
            row: cursor_row as usize,
            col: cursor_col,
            style: cursor_style_from_shape(cur.shape),
            hidden: matches!(cur.shape, CursorShape::Hidden),
        },
    );

    Some(GridSnapshot {
        cursor,
        display_offset,
        history_size,
        any_selected,
        any_selection_match,
        any_match,
        rows,
        cols,
    })
}

fn snapshot_cell(cell: &Cell, palette: &[Rgb; 256], colors: &PaintColors) -> RenderCell {
    let flags = cell.flags;
    if flags.contains(Flags::WIDE_CHAR_SPACER) || flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
        return RenderCell {
            spacer: true,
            ..RenderCell::default()
        };
    }

    let inverse = flags.contains(Flags::INVERSE);
    // Classic shell SGR 1;30–37 uses the corresponding bright ANSI
    // foreground. Mirror the snapshot renderer (MCP/export/search) so the live
    // grid agrees with it; indexed, truecolor and background values are left
    // untouched.
    let fg = match cell.fg {
        Color::Named(name) if flags.contains(Flags::BOLD) && (name as usize) < 8 => {
            Color::Indexed(name as u8 + 8)
        }
        color => color,
    };
    let (mut fgc, _) = resolve(fg, palette, colors.fg_rgb, colors.bg_rgb);
    let (bgc, bg_default) = resolve(cell.bg, palette, colors.fg_rgb, colors.bg_rgb);
    let (fgc, bgc, draw_bg) = if inverse {
        (bgc, fgc, true)
    } else {
        if flags.contains(Flags::HIDDEN) {
            fgc = bgc;
        }
        (fgc, bgc, !bg_default)
    };

    let mut rc = RenderCell {
        c: cell.c,
        marks: cell
            .zerowidth()
            .filter(|marks| !marks.is_empty())
            .map(Box::from),
        fg: rgb_to_hsla(fgc),
        bg: rgb_to_hsla(bgc),
        draw_bg,
        bold: flags.contains(Flags::BOLD) || flags.contains(Flags::BOLD_ITALIC),
        italic: flags.contains(Flags::ITALIC) || flags.contains(Flags::BOLD_ITALIC),
        strikeout: flags.contains(Flags::STRIKEOUT),
        underline: underline_kind(flags),
        underline_color: cell
            .underline_color()
            .map(|c| rgb_to_hsla(resolve(c, palette, colors.fg_rgb, colors.bg_rgb).0)),
        ..RenderCell::default()
    };

    if flags.contains(Flags::DIM) {
        rc.fg = dim_fg(rc.fg, bgc, colors.legible_dim);
    }
    // Kitty Unicode placeholder (U+10EEEE): the portrait is painted from the
    // image layer, so draw a blank here rather than a tofu box plus its row/
    // column diacritics (which would otherwise grid the image in raw foreground).
    if cell.c == '\u{10EEEE}' {
        rc.c = ' ';
        rc.marks = None;
    }
    mark_osc8(&mut rc, cell);
    rc
}

fn underline_kind(flags: Flags) -> UnderlineKind {
    if flags.contains(Flags::DOUBLE_UNDERLINE) {
        UnderlineKind::Double
    } else if flags.contains(Flags::UNDERCURL) {
        UnderlineKind::Curly
    } else if flags.contains(Flags::DOTTED_UNDERLINE) {
        UnderlineKind::Dotted
    } else if flags.contains(Flags::DASHED_UNDERLINE) {
        UnderlineKind::Dashed
    } else if flags.contains(Flags::UNDERLINE) {
        UnderlineKind::Single
    } else {
        UnderlineKind::None
    }
}

fn mark_osc8(rc: &mut RenderCell, cell: &Cell) {
    if rc.underline == UnderlineKind::None
        && rc.underline_color.is_none()
        && cell.hyperlink().is_some()
    {
        rc.underline = UnderlineKind::Dotted;
        rc.underline_color = Some(rc.fg.opacity(HELD_BACK_LINK_ALPHA));
        rc.osc8_dots = true;
    }
}

fn cursor_style_from_shape(shape: CursorShape) -> CursorStyle {
    match shape {
        CursorShape::Beam => CursorStyle::Bar,
        CursorShape::Underline => CursorStyle::Underline,
        CursorShape::HollowBlock => CursorStyle::HollowBlock,
        _ => CursorStyle::Block,
    }
}

fn rgb_to_hsla(c: Rgb) -> Hsla {
    gpui::Rgba {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: 1.0,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use metroterm_theme::{MetroTheme, MetroThemeMode, TerminalScheme};
    use metroterm_vt::{TerminalEmulator, TerminalGridSize};

    fn emu(cols: u16, rows: u16) -> TerminalEmulator {
        TerminalEmulator::new(
            TerminalGridSize {
                cols,
                rows,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            TerminalScheme::dark(),
            100,
        )
        .unwrap()
    }

    fn dark_colors() -> PaintColors {
        PaintColors::from_theme(&MetroTheme::for_mode(MetroThemeMode::Dark))
    }

    #[test]
    fn builds_ascii_cjk_and_applies_overlays() {
        let mut emu = emu(10, 2);
        emu.feed_bytes("ab 中\x1b[1;31mX\x1b[0m".as_bytes());
        let term = emu.term_handle();
        let colors = dark_colors();
        let overlays = vec![
            RowOverlay {
                selected: vec![true; 10],
                selection_match: vec![true; 10],
                match_hit: vec![false; 10],
                match_current: vec![false; 10],
                keyword_fg: vec![None; 10],
                link_hover: vec![false; 10],
            },
            RowOverlay {
                selected: vec![false; 10],
                selection_match: vec![false; 10],
                match_hit: vec![true; 10],
                match_current: vec![false; 10],
                keyword_fg: vec![None; 10],
                link_hover: vec![false; 10],
            },
        ];
        let mut buf = Vec::new();
        let snap = build_grid(
            &term,
            &colors.palette,
            &colors,
            2,
            10,
            &overlays,
            None,
            &mut buf,
            true,
        )
        .expect("grid built");

        assert_eq!(buf[0].c, 'a');
        assert!(buf[0].selected);
        assert!(buf[0].selection_match);
        assert_eq!(buf[3].c, '中');
        assert!(buf[4].spacer);
        assert_eq!(buf[5].c, 'X');
        assert!(buf[5].bold);
        assert!(buf[10].match_hit);
        assert_eq!(
            snap.cursor,
            Some(GridCursor {
                row: 0,
                col: 6,
                style: CursorStyle::Block,
                hidden: false,
            })
        );
        assert!(snap.any_selected);
        assert!(snap.any_selection_match);
        assert!(snap.any_match);
    }

    #[test]
    fn bold_named_ansi_brightens_but_leaves_truecolor_alone() {
        let colors = dark_colors();

        let mut bold = emu(10, 1);
        bold.feed_bytes(b"\x1b[1;31mX\x1b[0m");
        let bold_term = bold.term_handle();
        let mut buf = Vec::new();
        build_grid(
            &bold_term,
            &colors.palette,
            &colors,
            1,
            10,
            &[],
            None,
            &mut buf,
            true,
        )
        .unwrap();
        assert_eq!(buf[0].c, 'X');
        assert!(buf[0].bold);
        assert_eq!(
            buf[0].fg,
            rgb_to_hsla(colors.palette[9]),
            "bold red must use the bright ANSI red"
        );

        let mut plain = emu(10, 1);
        plain.feed_bytes(b"\x1b[31mY\x1b[0m");
        let plain_term = plain.term_handle();
        let mut buf = Vec::new();
        build_grid(
            &plain_term,
            &colors.palette,
            &colors,
            1,
            10,
            &[],
            None,
            &mut buf,
            true,
        )
        .unwrap();
        assert_eq!(buf[0].c, 'Y');
        assert!(!buf[0].bold);
        assert_eq!(
            buf[0].fg,
            rgb_to_hsla(colors.palette[1]),
            "non-bold red must stay on the normal ANSI red"
        );

        let mut truecolor = emu(10, 1);
        truecolor.feed_bytes(b"\x1b[38;2;1;2;3mZ\x1b[0m");
        let truecolor_term = truecolor.term_handle();
        let mut buf = Vec::new();
        build_grid(
            &truecolor_term,
            &colors.palette,
            &colors,
            1,
            10,
            &[],
            None,
            &mut buf,
            true,
        )
        .unwrap();
        assert_eq!(buf[0].c, 'Z');
        assert_eq!(
            buf[0].fg,
            rgb_to_hsla(Rgb { r: 1, g: 2, b: 3 }),
            "truecolor must pass through unchanged"
        );
    }

    #[test]
    fn keyword_overlay_replaces_foreground_only() {
        let mut emu = emu(10, 1);
        emu.feed_bytes(b"ERROR");
        let term = emu.term_handle();
        let colors = dark_colors();
        let keyword = Hsla {
            h: 0.5,
            s: 1.0,
            l: 0.5,
            a: 1.0,
        };
        let overlays = vec![RowOverlay {
            keyword_fg: vec![Some(keyword); 10],
            ..RowOverlay::default()
        }];
        let mut buf = Vec::new();
        build_grid(
            &term,
            &colors.palette,
            &colors,
            1,
            10,
            &overlays,
            None,
            &mut buf,
            true,
        )
        .unwrap();
        assert_eq!(buf[0].fg, keyword);
        assert_eq!(buf[0].c, 'E');
    }

    #[test]
    fn does_not_block_when_the_lock_is_held() {
        let mut emu = emu(20, 4);
        emu.feed_bytes(b"held");
        let term = emu.term_handle();
        let colors = dark_colors();
        let mut buf = Vec::new();

        let guard = term.lock();
        assert!(
            build_grid(
                &term,
                &colors.palette,
                &colors,
                4,
                20,
                &[],
                None,
                &mut buf,
                false
            )
            .is_none(),
            "a contended frame must not block"
        );
        drop(guard);

        assert!(
            build_grid(
                &term,
                &colors.palette,
                &colors,
                4,
                20,
                &[],
                None,
                &mut buf,
                false
            )
            .is_some(),
            "the frame after release succeeds"
        );
    }

    /// Phase 2 render baseline: build a 200x50 grid 1000 times and report the
    /// per-frame cost. Run with:
    /// `cargo test -p metroterm-terminal build_grid_throughput -- --ignored --nocapture`
    #[test]
    #[ignore = "performance baseline, run explicitly with --ignored"]
    fn build_grid_throughput() {
        const COLS: usize = 200;
        const ROWS: usize = 50;
        const FRAMES: usize = 1000;

        let mut emu = emu(COLS as u16, ROWS as u16);
        let mut text = String::new();
        for line in 0..ROWS {
            text.push_str(&format!(
                "line {line:02} | \x1b[1;31mERROR\x1b[0m caf\u{e9} \u{4e2d}\u{6587} \x1b[4munder\x1b[0m "
            ));
            text.push_str(&"x".repeat(COLS - 40));
            text.push_str("\r\n");
        }
        emu.feed_bytes(text.as_bytes());

        let term = emu.term_handle();
        let colors = dark_colors();
        let mut buf = Vec::new();

        let started = std::time::Instant::now();
        for _ in 0..FRAMES {
            build_grid(
                &term,
                &colors.palette,
                &colors,
                ROWS,
                COLS,
                &[],
                None,
                &mut buf,
                true,
            )
            .expect("grid built");
        }
        let elapsed = started.elapsed();

        assert_eq!(buf.len(), ROWS * COLS);
        println!(
            "build_grid_throughput: {}x{} grid, {FRAMES} frames in {:?} => {:.1} us/frame ({:.2} ms/frame)",
            COLS,
            ROWS,
            elapsed,
            elapsed.as_secs_f64() * 1e6 / FRAMES as f64,
            elapsed.as_secs_f64() * 1e3 / FRAMES as f64,
        );
    }

    #[test]
    fn wide_spacer_is_not_painted_twice() {
        let mut emu = emu(6, 1);
        emu.feed_bytes("中".as_bytes());
        let term = emu.term_handle();
        let colors = dark_colors();
        let mut buf = Vec::new();
        build_grid(
            &term,
            &colors.palette,
            &colors,
            1,
            6,
            &[],
            None,
            &mut buf,
            true,
        )
        .unwrap();
        assert_eq!(buf[0].c, '中');
        assert!(!buf[0].spacer);
        assert!(buf[1].spacer);
        assert_eq!(buf[1].c, '\0');
    }

    #[test]
    fn unicode_placeholder_cells_render_blank_without_tofu() {
        let mut emu = emu(10, 1);
        emu.feed_bytes(
            "\x1b[38;2;247;237;108m\u{10EEEE}\u{0305}\u{0305}AB".as_bytes(),
        );
        let term = emu.term_handle();
        let colors = dark_colors();
        let mut buf = Vec::new();
        build_grid(
            &term,
            &colors.palette,
            &colors,
            1,
            10,
            &[],
            None,
            &mut buf,
            true,
        )
        .unwrap();
        assert_eq!(buf[0].c, ' ', "placeholder must not draw a tofu glyph");
        assert!(
            buf[0].marks.is_none(),
            "row/column diacritics must not be drawn"
        );
        assert_eq!(buf[1].c, 'A');
        assert_eq!(buf[2].c, 'B');
    }
}
