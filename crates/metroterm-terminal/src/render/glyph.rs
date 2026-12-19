//! Glyph segmentation and fitting, ported from tty7's `element.rs`.
//!
//! These are the pure decisions the painter makes per row: how cells group
//! into shaped runs, how wide a run's ink may be, and how an icon is scaled.
//! Painting itself lives in `element.rs` (Task 4).

// The painter (Task 4) consumes these; until then only the tests exercise
// the icon/style helpers.
#![allow(dead_code)]

use gpui::{Bounds, Pixels, SharedString, StrikethroughStyle, UnderlineStyle, px};

use super::cell::{RenderCell, UnderlineKind};

/// Style shared by a run of cells; runs break when it changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphStyle {
    pub(crate) fg: gpui::Hsla,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) strikeout: bool,
    pub(crate) underline: UnderlineKind,
    pub(crate) underline_color: Option<gpui::Hsla>,
    pub(crate) link_hover: bool,
}

impl GlyphStyle {
    pub(crate) fn of(cell: &RenderCell) -> Self {
        Self {
            fg: cell.fg,
            bold: cell.bold,
            italic: cell.italic,
            strikeout: cell.strikeout,
            underline: cell.underline,
            underline_color: cell.underline_color,
            link_hover: cell.link_hover,
        }
    }

    pub fn draws_on_blanks(&self) -> bool {
        self.underline != UnderlineKind::None || self.strikeout || self.link_hover
    }

    pub fn underline_style(&self) -> Option<UnderlineStyle> {
        (matches!(self.underline, UnderlineKind::Single | UnderlineKind::Curly)
            || (self.link_hover && self.underline == UnderlineKind::None))
            .then(|| UnderlineStyle {
                thickness: px(1.),
                color: Some(self.underline_color.unwrap_or(self.fg)),
                wavy: self.underline == UnderlineKind::Curly,
            })
    }

    pub fn strikethrough_style(&self) -> Option<StrikethroughStyle> {
        self.strikeout.then_some(StrikethroughStyle {
            thickness: px(1.),
            color: Some(self.fg),
        })
    }
}

/// One shaped piece of a row.
#[derive(Debug, PartialEq)]
pub enum RowSeg {
    Run {
        start: usize,
        cells: usize,
        text: String,
    },
    Wide {
        start: usize,
        cells: usize,
        text: SharedString,
    },
    Solo {
        col: usize,
    },
    Cluster {
        col: usize,
        cells: usize,
        text: String,
        wide_base: bool,
    },
}

fn is_blank(cell: &RenderCell) -> bool {
    (cell.c == '\0' || cell.c == ' ') && cell.marks.is_none()
}

fn push_cell(text: &mut String, cell: &RenderCell) {
    text.push(cell.c);
    text.extend(cell.marks.iter().flat_map(|marks| marks.iter()));
}

fn is_sara_am(c: char) -> bool {
    matches!(c, '\u{0E33}' | '\u{0EB3}')
}

fn sara_am_at(row: &[RenderCell], col: usize) -> Option<&RenderCell> {
    row.get(col)
        .filter(|cell| !cell.spacer && is_sara_am(cell.c))
}

fn is_regional_indicator(c: char) -> bool {
    matches!(c, '\u{1F1E6}'..='\u{1F1FF}')
}

fn regional_indicator_at(row: &[RenderCell], col: usize) -> Option<&RenderCell> {
    row.get(col)
        .filter(|cell| !cell.spacer && is_regional_indicator(cell.c))
}

fn char_string(c: char) -> SharedString {
    SharedString::from(c.to_string())
}

/// Group a row's cells into shaped runs, wide glyphs, clusters and solos.
pub fn segment_row(row: &[RenderCell]) -> Vec<RowSeg> {
    let mut segs = Vec::new();
    let mut col = 0;
    while col < row.len() {
        let cell = &row[col];
        if cell.spacer {
            col += 1;
            continue;
        }
        if is_blank(cell) {
            let style = GlyphStyle::of(cell);
            if style.underline == UnderlineKind::None && !style.strikeout {
                col += 1;
                continue;
            }
            let start = col;
            let mut text = String::new();
            while col < row.len()
                && !row[col].spacer
                && is_blank(&row[col])
                && GlyphStyle::of(&row[col]) == style
            {
                text.push(' ');
                col += 1;
            }
            segs.push(RowSeg::Run {
                start,
                cells: col - start,
                text,
            });
            continue;
        }
        // Ahead of the marks branch: a stray mark on either half must not
        // split the pair, or the other half paints as a lettered box.
        if is_regional_indicator(cell.c)
            && let Some(next) = regional_indicator_at(row, col + 1)
        {
            let mut text = String::with_capacity(8);
            push_cell(&mut text, cell);
            push_cell(&mut text, next);
            segs.push(RowSeg::Cluster {
                col,
                cells: 2,
                text,
                wide_base: false,
            });
            col += 2;
            continue;
        }
        if let Some(marks) = &cell.marks {
            let wide_base = col + 1 < row.len() && row[col + 1].spacer;
            let mut cells = if wide_base { 2 } else { 1 };
            let mut text = String::with_capacity(1 + marks.len());
            push_cell(&mut text, cell);
            if !wide_base
                && !is_sara_am(cell.c)
                && let Some(am) = sara_am_at(row, col + 1)
            {
                push_cell(&mut text, am);
                cells = 2;
            }
            segs.push(RowSeg::Cluster {
                col,
                cells,
                text,
                wide_base,
            });
            col += cells;
            continue;
        }
        if !cell.c.is_ascii_graphic() {
            if col + 1 < row.len() && row[col + 1].spacer {
                segs.push(RowSeg::Wide {
                    start: col,
                    cells: 2,
                    text: char_string(cell.c),
                });
                col += 2;
            } else if !is_sara_am(cell.c)
                && let Some(am) = sara_am_at(row, col + 1)
            {
                let mut text = String::with_capacity(2);
                push_cell(&mut text, cell);
                push_cell(&mut text, am);
                segs.push(RowSeg::Cluster {
                    col,
                    cells: 2,
                    text,
                    wide_base: false,
                });
                col += 2;
            } else {
                segs.push(RowSeg::Solo { col });
                col += 1;
            }
            continue;
        }

        let style = GlyphStyle::of(cell);
        let start = col;
        let mut text = String::new();
        text.push(cell.c);
        let mut cells = 1;
        col += 1;
        let mut gap = 0;
        while col < row.len() {
            let c = &row[col];
            if is_blank(c) && !c.spacer {
                if style.draws_on_blanks() {
                    break;
                }
                gap += 1;
                col += 1;
                continue;
            }
            if c.spacer
                || c.marks.is_some()
                || !c.c.is_ascii_graphic()
                || GlyphStyle::of(c) != style
            {
                break;
            }
            for _ in 0..gap {
                text.push(' ');
            }
            cells += gap;
            gap = 0;
            text.push(c.c);
            cells += 1;
            col += 1;
        }
        segs.push(RowSeg::Run { start, cells, text });
    }
    segs
}

/// How much room a run's ink gets, in pixels.
pub fn seg_budget(
    solo: bool,
    measured: bool,
    cells: usize,
    room: bool,
    cell_width: Pixels,
) -> Pixels {
    if solo {
        if room || !measured {
            cell_width * 2.
        } else {
            cell_width
        }
    } else if room {
        cell_width * (cells as f32 + 1.)
    } else {
        cell_width * (cells as f32 + 0.25)
    }
}

/// How much to shrink a segment so its ink stops inside its budget. Never
/// more than 1.
pub fn fit_scale(ink: Pixels, budget: Pixels) -> f32 {
    if ink <= budget || ink <= px(0.) {
        1.
    } else {
        budget.as_f32() / ink.as_f32()
    }
}

/// How much to shrink a glyph so its ink height fits `height`. Never more
/// than 1.
pub fn fit_height_scale(ink_height: Pixels, height: Pixels) -> f32 {
    if ink_height <= height || ink_height <= px(0.) {
        1.
    } else {
        height.as_f32() / ink_height.as_f32()
    }
}

/// The most an icon is ever enlarged by.
const MAX_ICON_GROWTH: f32 = 2.;

/// Whether a character is an icon (a Unicode Private Use Area code point).
pub fn is_icon(c: char) -> bool {
    matches!(
        c as u32,
        0xE000..=0xE0AF | 0xE0D8..=0xF8FF | 0xF_0000..=0xF_FFFD | 0x10_0000..=0x10_FFFD
    )
}

/// Whether the cell after an icon can lend it room.
pub fn lends_to_icon(row: &[RenderCell], start: usize, cells: usize) -> bool {
    let Some(icon) = row.get(start) else {
        return false;
    };
    let Some(next) = row.get(start + cells) else {
        return true;
    };
    is_blank(next)
        && next.selected == icon.selected
        && next.draw_bg == icon.draw_bg
        && (!icon.draw_bg || next.bg == icon.bg)
        && next.match_hit == icon.match_hit
        && next.match_current == icon.match_current
        && !GlyphStyle::of(next).draws_on_blanks()
}

/// How to size an icon a fallback face supplied, and how many cells it spans.
///
/// `height` is the target ink height — callers pass the primary face's letter
/// scale, not the em box, so an already em-sized icon stops at that height
/// instead of being grown to fill a lending cell.
pub fn icon_fit(
    ink: Bounds<Pixels>,
    cell_width: Pixels,
    cells: usize,
    lend: bool,
    height: Pixels,
) -> (f32, usize) {
    let (w, h) = (ink.size.width.as_f32(), ink.size.height.as_f32());
    if !(w > 0. && h > 0.) {
        return (1., cells);
    }
    let fit = |cells: usize| {
        let scale = (cell_width.as_f32() * cells as f32 / w)
            .min(height.as_f32() / h)
            .min(MAX_ICON_GROWTH);
        if (1. ..=1.02).contains(&scale) {
            1.
        } else {
            scale
        }
    };
    let own = fit(cells);
    if lend && fit(cells + 1) > own {
        (fit(cells + 1), cells + 1)
    } else {
        (own, cells)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    fn cell(c: char) -> RenderCell {
        RenderCell {
            c,
            ..RenderCell::default()
        }
    }

    fn spacer() -> RenderCell {
        RenderCell {
            spacer: true,
            ..RenderCell::default()
        }
    }

    #[test]
    fn ascii_run_groups_contiguous_cells() {
        let row = vec![cell('a'), cell('b'), cell('c')];
        assert_eq!(
            segment_row(&row),
            vec![RowSeg::Run {
                start: 0,
                cells: 3,
                text: "abc".to_owned()
            }]
        );
    }

    #[test]
    fn cjk_wide_char_and_spacer_form_one_wide_segment() {
        let row = vec![cell('中'), spacer()];
        let segs = segment_row(&row);
        assert_eq!(segs.len(), 1);
        assert!(matches!(
            &segs[0],
            RowSeg::Wide { start: 0, cells: 2, text } if text.as_ref() == "中"
        ));
    }

    #[test]
    fn powerline_separator_is_a_solo() {
        let row = vec![cell('\u{E0B0}')];
        assert_eq!(segment_row(&row), vec![RowSeg::Solo { col: 0 }]);
    }

    #[test]
    fn combining_marks_form_a_cluster() {
        let mut marked = cell('e');
        marked.marks = Some(Box::from(['\u{0301}']));
        let row = vec![marked];
        let segs = segment_row(&row);
        assert_eq!(segs.len(), 1);
        assert!(matches!(
            &segs[0],
            RowSeg::Cluster { col: 0, cells: 1, text, wide_base: false } if text == "e\u{0301}"
        ));
    }

    #[test]
    fn icon_fit_targets_height_not_two_cell_growth() {
        // An em-sized Font Awesome folder (7.0 x 6.5 at font size 10) beside a
        // blank cell: grown to fill two cells it would reach full em height and
        // look like a blob; with the letter-scale height target it stops there.
        let ink = Bounds::new(point(px(0.0), px(0.0)), size(px(7.0), px(6.5)));
        let (scale, spans) = icon_fit(ink, px(5.5), 1, true, px(7.0));
        assert_eq!(spans, 2);
        assert!((scale * 6.5 - 7.0).abs() < 0.01);
        assert!(scale < (11.0_f32 / 7.0).min(2.0));
        // A tiny icon still grows toward the target, capped at 2x.
        let tiny = Bounds::new(point(px(0.0), px(0.0)), size(px(3.0), px(3.0)));
        let (scale, spans) = icon_fit(tiny, px(5.5), 1, true, px(7.0));
        assert_eq!(spans, 2);
        assert!((scale - 2.0).abs() < 0.01);
    }

    #[test]
    fn fit_height_scale_only_shrinks() {
        assert_eq!(fit_height_scale(px(28.), px(14.)), 0.5);
        assert_eq!(fit_height_scale(px(12.), px(14.)), 1.);
        assert_eq!(fit_height_scale(px(0.), px(14.)), 1.);
    }

    #[test]
    fn fit_scale_only_shrinks() {
        assert_eq!(fit_scale(px(20.), px(10.)), 0.5);
        assert_eq!(fit_scale(px(5.), px(10.)), 1.);
        assert_eq!(fit_scale(px(0.), px(10.)), 1.);
    }

    #[test]
    fn seg_budget_widens_with_room_and_cells() {
        let w = px(10.);
        assert_eq!(seg_budget(true, true, 1, true, w), px(20.));
        assert_eq!(seg_budget(true, true, 1, false, w), px(10.));
        assert_eq!(seg_budget(false, true, 3, true, w), px(40.));
        assert_eq!(seg_budget(false, true, 3, false, w), px(32.5));
    }
}
