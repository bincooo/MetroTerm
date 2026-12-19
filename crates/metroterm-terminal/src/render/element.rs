//! The terminal `Element` and its painting pass.
//!
//! Ported from tty7's `terminal/element.rs` (`TerminalElement`, the `Element`
//! impl, `paint_backgrounds`, `paint_cell_runs`, `paint_glyphs`,
//! `paint_special_underlines`, `paint_cursor`, `paint_marked`, powerline
//! shapes and `CellGeom`). Images are painted by `paint_images` at the
//! below-background, below-text and above-text layers. The paint phase also
//! installs the IME handler and the mouse listeners, which gpui only accepts
//! while drawing. The frame's fonts, colours, grid, images and cursor come
//! from [`RenderFrame`], which `TerminalView` builds.

use std::cell::RefCell;
use std::collections::HashMap;

use gpui::{
    App, BorderStyle, Bounds, ContentMask, DispatchPhase, Element, ElementId, Font, FontStyle,
    FontWeight, GlobalElementId, Hitbox, HitboxBehavior, HitboxId, Hsla, InspectorElementId,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Rgba,
    SharedString, Size, Style, TextAlign, TextRun, Window, fill, outline, point, px, relative,
    size,
};
use metroterm_vt::media::VtImageLayer;
use metroterm_vt::{ScrollCommand, TerminalGridSize};

use super::cell::{CursorStyle, GridSnapshot, RenderCell, UnderlineKind, build_grid};
use super::colors::{PaintColors, dim_fg};
use super::glyph::{
    GlyphStyle, RowSeg, fit_height_scale, fit_scale, icon_fit, is_icon, lends_to_icon,
    seg_budget, segment_row,
};
use super::images::paint_images;
use super::{GhostGlyphs, RenderFrame};
use crate::TerminalView;

/// Whether the platform's `typographic_bounds` is the glyph's ink.
///
/// CoreText and DirectWrite answer with the ink box; cosmic-text answers with
/// the advance box pinned to the baseline, so on Linux the shrink-only rule is
/// kept for icons too.
const INK_BOUNDS_ARE_INK: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// One cell's grid geometry in window coordinates.
#[derive(Clone, Copy, Debug)]
pub struct CellGeom {
    pub origin: Point<Pixels>,
    pub cell_width: Pixels,
    pub line_height: Pixels,
    pub cols: usize,
    pub rows: usize,
}

impl CellGeom {
    /// The pixel rectangle covering `span` cells of `row` starting at `col`.
    #[must_use]
    pub fn cell_rect(&self, row: usize, col: usize, span: usize) -> Bounds<Pixels> {
        let x = self.origin.x + self.cell_width * (col as f32);
        let y = self.origin.y + self.line_height * (row as f32);
        Bounds::new(
            point(x, y),
            size(self.cell_width * (span as f32), self.line_height),
        )
    }

    /// Map a window position to `(col, row, left_half)`.
    ///
    /// Positions outside the grid clamp to the nearest cell; `left_half` is
    /// `true` in the left half of the cell, which mouse selection uses to pick
    /// a cell boundary.
    #[must_use]
    pub fn pos_to_cell(&self, pos: Point<Pixels>) -> (usize, usize, bool) {
        let lx = (pos.x - self.origin.x).as_f32().max(0.);
        let ly = (pos.y - self.origin.y).as_f32().max(0.);
        let colf = lx / self.cell_width.as_f32();
        let col = (colf.floor() as usize).min(self.cols.saturating_sub(1));
        let row =
            ((ly / self.line_height.as_f32()).floor() as usize).min(self.rows.saturating_sub(1));
        let left = (colf - colf.floor()) <= 0.5;
        (col, row, left)
    }
}

/// The terminal grid as a GPUI element.
pub struct TerminalElement {
    view: gpui::Entity<TerminalView>,
}

impl TerminalElement {
    pub fn new(view: gpui::Entity<TerminalView>) -> Self {
        Self { view }
    }

    /// Install this frame's mouse listeners, scoped to the grid hitbox.
    ///
    /// `Window::on_mouse_event` is a paint-phase API (it debug-asserts the
    /// draw phase), so this runs at the end of `paint` rather than in
    /// `prepaint`. The element hit-tests with its laid-out [`CellGeom`] and
    /// forwards the cell, not a pixel position, to the view.
    fn register_mouse_handlers(&self, geom: CellGeom, hitbox: HitboxId, window: &mut Window) {
        let view = self.view.clone();
        window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
            if !phase.bubble() || !hitbox.is_hovered(window) {
                return;
            }
            let (col, row, _left) = geom.pos_to_cell(ev.position);
            let button = ev.button;
            view.update(cx, |view, cx| {
                view.handle_canvas_mouse_down(button, ev, col as u16, row as u16, window, cx);
            });
        });

        let view = self.view.clone();
        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
            if !phase.bubble() {
                return;
            }
            let (col, row, _left) = geom.pos_to_cell(ev.position);
            let inside = hitbox.is_hovered(window);
            view.update(cx, |view, cx| {
                view.handle_canvas_mouse_move(ev, col as u16, row as u16, inside, cx);
            });
        });

        let view = self.view.clone();
        window.on_mouse_event(move |ev: &MouseUpEvent, phase, _window, cx| {
            if !phase.bubble() {
                return;
            }
            let (col, row, _left) = geom.pos_to_cell(ev.position);
            let button = ev.button;
            view.update(cx, |view, cx| {
                view.handle_canvas_mouse_up(button, ev, col as u16, row as u16, cx);
            });
        });
    }

    /// Keep a scrollbar-thumb drag alive outside the 10px track.
    ///
    /// The press that starts a drag is a normal div listener on the track, but
    /// the pointer easily leaves that 10px strip mid-drag. These capture-phase
    /// listeners run window-wide while `sb_dragging` is set and stop
    /// propagation so the grid handlers never also see the drag. `viewport_h`
    /// is the full canvas height (the element plus its vertical padding).
    fn register_scrollbar_drag_handlers(&self, viewport_h: Pixels, window: &mut Window) {
        let viewport_h = viewport_h / px(1.0);

        let view = self.view.clone();
        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            if ev.pressed_button != Some(MouseButton::Left) {
                // A release can be lost to a focus change or pointer capture;
                // end the drag rather than keep scrolling on hover moves.
                cx.stop_propagation();
                view.update(cx, |view, cx| {
                    if view.sb_dragging.take().is_some() {
                        cx.notify();
                    }
                });
                return;
            }
            cx.stop_propagation();
            view.update(cx, |view, cx| {
                // Read the live drag state: this handler is re-installed each
                // paint, and the row may already have advanced.
                let Some((start_mouse_y, start_row, cur_row)) = view.sb_dragging else {
                    return;
                };
                let sb = view.snapshot.scrollbar;
                let target_row = crate::compute_scrollbar_drag_row(
                    start_mouse_y,
                    ev.position.y / px(1.0),
                    start_row,
                    viewport_h,
                    sb.total_rows,
                    sb.viewport_rows,
                );
                if target_row != cur_row {
                    view.sb_dragging = Some((start_mouse_y, start_row, target_row));
                    view.session.scroll(ScrollCommand::Row(target_row));
                    cx.notify();
                }
            });
        });

        let view = self.view.clone();
        window.on_mouse_event(move |ev: &MouseUpEvent, phase, _window, cx| {
            if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                cx.stop_propagation();
                view.update(cx, |view, cx| {
                    view.sb_dragging = None;
                    cx.notify();
                });
            }
        });
    }
}

pub struct PrepaintState {
    frame: RenderFrame,
    geom: CellGeom,
    hitbox: Hitbox,
    buf: Vec<RenderCell>,
    snap: Option<GridSnapshot>,
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        style.flex_grow = 1.0;
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let _t0 = std::time::Instant::now();
        let mut frame = self.view.read(cx).render_frame(cx);

        let cell_width = frame.cell_width.max(px(1.));
        let line_height = frame.line_height.max(px(1.));
        let cols = (bounds.size.width.as_f32() / cell_width.as_f32())
            .floor()
            .max(1.0) as usize;
        let rows = (bounds.size.height.as_f32() / line_height.as_f32())
            .floor()
            .max(1.0) as usize;

        let geom = CellGeom {
            origin: point(bounds.origin.x, bounds.origin.y),
            cell_width,
            line_height,
            cols,
            rows,
        };
        // Image placement depends on the laid-out cell geometry, which only the
        // element knows; `render_frame` leaves this list empty.
        frame.images = self
            .view
            .read(cx)
            .image_placements(&geom, window.scale_factor());

        // Auto-fit the PTY/grid to the laid-out viewport. This mirrors the
        // legacy canvas: the resize is deferred to the next frame so the
        // current frame can still paint with the grid it already has.
        let avail_cols = ((bounds.size.width / cell_width).floor() as u16).max(20);
        let avail_rows = ((bounds.size.height / line_height).floor() as u16).max(6);
        let cell_w_px = (cell_width / px(1.0)).round().max(6.0) as u16;
        let cell_h_px = (line_height / px(1.0)).round().max(12.0) as u16;
        let view = self.view.clone();
        window.on_next_frame(move |_window, cx| {
            view.update(cx, |this, _cx| {
                this.last_bounds = Some(bounds);
                if this.last_grid_dims != (avail_cols, avail_rows) {
                    this.last_grid_dims = (avail_cols, avail_rows);
                    this.session.resize(TerminalGridSize {
                        cols: avail_cols,
                        rows: avail_rows,
                        cell_width_px: cell_w_px,
                        cell_height_px: cell_h_px,
                    });
                }
            });
        });

        // Reuse the previous frame's buffer so a contended lock can repaint
        // it unchanged instead of waiting.
        let (mut buf, prev) = self.view.update(cx, |view, _| {
            (std::mem::take(&mut view.grid_buf), view.grid_snap.clone())
        });
        let must_block = frame.must_block
            || prev.is_none()
            || prev
                .as_ref()
                .is_some_and(|prev| prev.rows != rows || prev.cols != cols)
            // A missing paired paint leaves an empty buffer; force a fresh
            // build rather than let a later contended frame index it.
            || buf.len() != rows * cols;
        let built = build_grid(
            &frame.term,
            &frame.colors.palette,
            &frame.colors,
            rows,
            cols,
            &frame.overlays,
            prev.as_ref(),
            &mut buf,
            must_block,
        );
        let built_ok = built.is_some();
        let snap = built.or(prev);

        // One hitbox scopes the paint-phase mouse listeners to the grid.
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);

        if crate::key_debug_enabled() {
            eprintln!(
                "KEYDBG prepaint us={} built={} t={:?}",
                _t0.elapsed().as_micros(),
                built_ok,
                std::time::Instant::now()
            );
        }
        PrepaintState {
            frame,
            geom,
            hitbox,
            buf,
            snap,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let _pt = std::time::Instant::now();
        let frame = &prepaint.frame;
        let geom = prepaint.geom;
        let buf = std::mem::take(&mut prepaint.buf);

        let Some(snap) = prepaint.snap.clone() else {
            // Nothing was ever built (zero-sized viewport): keep the buffer
            // for the next frame and draw nothing.
            self.view.update(cx, |view, _| view.grid_buf = buf);
            return;
        };

        let has_focus = self.view.read(cx).focus_handle.is_focused(window);
        let focused = has_focus || frame.active_for_blink;

        // Route IME composition/commits to the terminal. `handle_input` is a
        // paint-phase API (it debug-asserts the draw phase), so it cannot live
        // in `prepaint`. The find field owns the input handler while it is
        // open (its anchor installs an `ElementInputHandler`), so do not
        // compete with it here.
        if !self.view.read(cx).find_open {
            let cursor_bounds = snap
                .cursor
                .map(|cursor| geom.cell_rect(cursor.row, cursor.col, 1));
            let focus_handle = self.view.read(cx).focus_handle.clone();
            window.handle_input(
                &focus_handle,
                super::input::TerminalInputHandler::new(self.view.clone(), cursor_bounds),
                cx,
            );
            // The platform caches the IME anchor; without this the candidate
            // window would not follow the terminal cursor.
            if has_focus {
                window.invalidate_character_coordinates();
            }
        }

        let cursor_visible = frame.cursor_visible;
        let cursor = snap.cursor.filter(|cursor| !cursor.hidden).map(|cursor| {
            // A focused pane honours the preference override unless the
            // program asked for a hollow block; an unfocused pane keeps the
            // program's shape and is drawn as an outline.
            let style = if focused && cursor.style != CursorStyle::HollowBlock {
                frame.cursor_style_override.unwrap_or(cursor.style)
            } else {
                cursor.style
            };
            (cursor.row, cursor.col, style)
        });

        // Dim into a temporary so the stored buffer stays undimmed: a later
        // frame that cannot take the terminal lock repaints it as-is.
        let dimmed;
        let painted: &[RenderCell] = if frame.dim < 1.0 {
            dimmed = buf
                .iter()
                .cloned()
                .map(|cell| dim_cell(cell, frame.dim, frame.under))
                .collect::<Vec<_>>();
            &dimmed
        } else {
            &buf
        };
        let colors = if frame.dim < 1.0 {
            dim_colors(frame.colors, frame.dim, frame.under)
        } else {
            frame.colors
        };
        let cursor_fill = if frame.dim < 1.0 {
            blend_toward(frame.cursor_fill, frame.dim, frame.under)
        } else {
            frame.cursor_fill
        };
        let picked_row_bg = if frame.dim < 1.0 {
            blend_toward(frame.picked_row_bg, frame.dim, frame.under)
        } else {
            frame.picked_row_bg
        };

        // Clip the grid to the element, but widen the mask by the wrap's
        // horizontal padding so the picked-row band can span from the gutter's
        // right edge across the left/right padding instead of leaving a seam.
        let content_bounds = Bounds::new(
            point(bounds.origin.x - px(crate::TERMINAL_PAD_X), bounds.origin.y),
            size(
                bounds.size.width + px(crate::TERMINAL_PAD_X * 2.0),
                bounds.size.height,
            ),
        );
        window.with_content_mask(
            Some(ContentMask {
                bounds: content_bounds,
            }),
            |window| {
                paint_images(window, &geom, VtImageLayer::BelowBackground, &frame.images);
                if let Some((start, count)) = frame.picked_rows {
                    let band = Bounds::new(
                        point(
                            content_bounds.origin.x,
                            geom.origin.y + geom.line_height * (start as f32),
                        ),
                        size(content_bounds.size.width, geom.line_height * (count as f32)),
                    );
                    window.paint_quad(fill(band, picked_row_bg));
                }
                paint_backgrounds(window, &geom, painted, frame.background_alpha);
                // Other occurrences of the selected text sit beneath the selection.
                if snap.any_selection_match {
                    paint_cell_runs(window, &geom, painted, colors.selection_match_bg, |cell| {
                        cell.selection_match
                    });
                }
                if snap.any_selected {
                    paint_cell_runs(window, &geom, painted, colors.selection_bg, |cell| {
                        cell.selected
                    });
                }
                if snap.any_match {
                    paint_cell_runs(window, &geom, painted, colors.match_bg, |cell| {
                        cell.match_hit && !cell.match_current
                    });
                    paint_cell_runs(window, &geom, painted, colors.current_match_bg, |cell| {
                        cell.match_current
                    });
                }
                paint_images(window, &geom, VtImageLayer::BelowText, &frame.images);
                paint_glyphs(
                    window,
                    cx,
                    &geom,
                    painted,
                    frame.font_size,
                    &frame.font,
                    frame.font_bold.as_ref(),
                    frame.font_italic.as_ref(),
                    frame.render_bold,
                );
                paint_images(window, &geom, VtImageLayer::AboveText, &frame.images);
                paint_special_underlines(window, &geom, painted, window.scale_factor());
                paint_cursor(
                    window,
                    &geom,
                    cursor,
                    focused,
                    cursor_visible,
                    frame.cursor_h,
                    cursor_fill,
                    colors.caret,
                );
                // Painted after the cursor so the first ghost glyph is not hidden
                // under the block cursor.
                if let Some(ghost) = &frame.ghost {
                    paint_ghost(
                        window,
                        cx,
                        &geom,
                        ghost,
                        frame.font_size,
                        &frame.font,
                        dim_fg(colors.default_fg, colors.bg_rgb, colors.legible_dim),
                    );
                }
                paint_marked(
                    window,
                    cx,
                    &geom,
                    // The IME composition must show even when the program hid the
                    // terminal cursor, so this uses the raw cursor rather than the
                    // painted one.
                    snap.cursor.map(|cursor| (cursor.row, cursor.col)),
                    &frame.marked_text,
                    frame.font_size,
                    &frame.font,
                    colors.default_fg,
                    colors.default_bg,
                );
            },
        );

        self.register_mouse_handlers(geom, prepaint.hitbox.id, window);
        if self.view.read(cx).sb_dragging.is_some() {
            let viewport_h =
                bounds.size.height + px(crate::TERMINAL_PAD_Y + crate::TERMINAL_PAD_BOTTOM);
            self.register_scrollbar_drag_handlers(viewport_h, window);
        }

        self.view.update(cx, |view, _| {
            view.grid_buf = buf;
            view.grid_snap = Some(snap);
        });
        if crate::key_debug_enabled() {
            eprintln!("KEYDBG paint us={}", _pt.elapsed().as_micros());
        }
    }
}

fn paint_backgrounds(window: &mut Window, geom: &CellGeom, buf: &[RenderCell], alpha: u8) {
    let alpha = f32::from(alpha) / 255.0;
    for row in 0..geom.rows {
        let mut col = 0;
        while col < geom.cols {
            let cell = &buf[row * geom.cols + col];
            if !cell.draw_bg {
                col += 1;
                continue;
            }
            let mut bg = cell.bg;
            // The terminal surface composites over the window background; a
            // translucent setting scales explicit cell backgrounds too.
            bg.a *= alpha;
            let start = col;
            while col < geom.cols {
                let c = &buf[row * geom.cols + col];
                if c.spacer || (c.draw_bg && c.bg == cell.bg) {
                    col += 1;
                } else {
                    break;
                }
            }
            window.paint_quad(fill(geom.cell_rect(row, start, col - start), bg));
        }
    }
}

fn paint_cell_runs(
    window: &mut Window,
    geom: &CellGeom,
    buf: &[RenderCell],
    color: Hsla,
    mut covered: impl FnMut(&RenderCell) -> bool,
) {
    for row in 0..geom.rows {
        let mut col = 0;
        while col < geom.cols {
            if !covered(&buf[row * geom.cols + col]) {
                col += 1;
                continue;
            }
            let start = col;
            while col < geom.cols {
                let cell = &buf[row * geom.cols + col];
                if covered(cell) || cell.spacer {
                    col += 1;
                } else {
                    break;
                }
            }
            window.paint_quad(fill(geom.cell_rect(row, start, col - start), color));
        }
    }
}

fn for_each_special_underline(
    bounds: Bounds<Pixels>,
    kind: UnderlineKind,
    scale: f32,
    mut draw: impl FnMut(Bounds<Pixels>),
) {
    let scale = scale.max(0.1);
    let snap = |v: f32| (v * scale).round() / scale;
    let device_px = 1. / scale;
    let x0 = snap(bounds.origin.x.as_f32());
    let x1 = snap((bounds.origin.x + bounds.size.width).as_f32());
    let y1 = snap((bounds.origin.y + bounds.size.height).as_f32());
    let line = |y: f32, start: f32, end: f32| {
        Bounds::new(
            point(px(start), px(y)),
            size(px((end - start).max(0.)), px(device_px)),
        )
    };

    match kind {
        UnderlineKind::Double => {
            draw(line(y1 - 4. * device_px, x0, x1));
            draw(line(y1 - 2. * device_px, x0, x1));
        }
        UnderlineKind::Dotted | UnderlineKind::Dashed => {
            let (on, off) = if kind == UnderlineKind::Dotted {
                (1., 1.)
            } else {
                (3., 2.)
            };
            let mut x = x0;
            while x < x1 {
                draw(line(y1 - 2. * device_px, x, (x + on).min(x1)));
                x += on + off;
            }
        }
        _ => {}
    }
}

fn paint_special_underlines(window: &mut Window, geom: &CellGeom, buf: &[RenderCell], scale: f32) {
    for row in 0..geom.rows {
        let row_base = row * geom.cols;
        let mut col = 0;
        while col < geom.cols {
            let cell = &buf[row_base + col];
            if !matches!(
                cell.underline,
                UnderlineKind::Double | UnderlineKind::Dotted | UnderlineKind::Dashed
            ) {
                col += 1;
                continue;
            }
            let kind = cell.underline;
            let color = cell.underline_color.unwrap_or(cell.fg);
            let start = col;
            col += 1;
            while col < geom.cols {
                let next = &buf[row_base + col];
                if next.spacer
                    || (next.underline == kind && next.underline_color.unwrap_or(next.fg) == color)
                {
                    col += 1;
                } else {
                    break;
                }
            }
            for_each_special_underline(
                geom.cell_rect(row, start, col - start),
                kind,
                scale,
                |rect| {
                    window.paint_quad(fill(rect, color));
                },
            );
        }
    }
}

fn build_font(base: &Font, bold: bool, italic: bool) -> Font {
    let mut font = base.clone();
    font.weight = if bold {
        FontWeight::BOLD
    } else {
        FontWeight::NORMAL
    };
    font.style = if italic {
        FontStyle::Italic
    } else {
        FontStyle::Normal
    };
    // Features (including the ligature policy) are encoded on the frame's
    // base font by `render_frame`; trust it rather than second-guessing an
    // empty list, which is exactly what "ligatures on" produces.
    font
}

fn is_blank(cell: &RenderCell) -> bool {
    (cell.c == '\0' || cell.c == ' ') && cell.marks.is_none()
}

type InkBoundsCache = (
    Pixels,
    HashMap<(gpui::FontId, char), Option<Bounds<Pixels>>>,
);

thread_local! {
    static CHAR_STRINGS: RefCell<HashMap<char, SharedString>> = RefCell::new(HashMap::new());
    /// Measured ink bounds and the font size they were measured at.
    static INK_BOUNDS: RefCell<InkBoundsCache> =
        RefCell::new((px(0.), HashMap::new()));
}

fn char_string(c: char) -> SharedString {
    CHAR_STRINGS.with(|strings| {
        let mut strings = strings.borrow_mut();
        if strings.len() > 32_768 {
            strings.clear();
        }
        strings
            .entry(c)
            .or_insert_with(|| SharedString::from(c.to_string()))
            .clone()
    })
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum PowerlineShape {
    TriangleRight,
    TriangleLeft,
    HalfCircleRight,
    HalfCircleLeft,
    SlantLowerLeft,
    SlantLowerRight,
    SlantUpperLeft,
    SlantUpperRight,
}

impl PowerlineShape {
    fn of(c: char) -> Option<Self> {
        Some(match c {
            '\u{e0b0}' => Self::TriangleRight,
            '\u{e0b2}' => Self::TriangleLeft,
            '\u{e0b4}' => Self::HalfCircleRight,
            '\u{e0b6}' => Self::HalfCircleLeft,
            '\u{e0b8}' => Self::SlantLowerLeft,
            '\u{e0ba}' => Self::SlantLowerRight,
            '\u{e0bc}' => Self::SlantUpperLeft,
            '\u{e0be}' => Self::SlantUpperRight,
            _ => return None,
        })
    }

    fn closing_edge_x(self, bounds: Bounds<Pixels>) -> Pixels {
        match self {
            Self::TriangleRight
            | Self::HalfCircleRight
            | Self::SlantLowerLeft
            | Self::SlantUpperLeft => bounds.left(),
            Self::TriangleLeft
            | Self::HalfCircleLeft
            | Self::SlantLowerRight
            | Self::SlantUpperRight => bounds.right(),
        }
    }
}

fn powerline_path(bounds: Bounds<Pixels>, shape: PowerlineShape) -> Option<gpui::Path> {
    let (x0, y0) = (bounds.origin.x, bounds.origin.y);
    let (x1, y1) = (x0 + bounds.size.width, y0 + bounds.size.height);
    let ymid = y0 + bounds.size.height / 2.;

    let tri = |a: Point<Pixels>, b: Point<Pixels>, c: Point<Pixels>| {
        let mut path = gpui::PathBuilder::fill();
        path.move_to(a);
        path.line_to(b);
        path.line_to(c);
        path.build().ok()
    };
    let half_circle = |anchor_x: Pixels, dir: f32| {
        const SEGS: usize = 12;

        let (rx, ry) = (bounds.size.width.as_f32(), bounds.size.height.as_f32() / 2.);

        let at = |scale: f32, theta: f32| {
            let x = anchor_x.as_f32() + dir * rx * scale * theta.cos();
            let y = ymid.as_f32() + ry * scale * theta.sin();
            point(
                px(x.clamp(x0.as_f32(), x1.as_f32())),
                px(y.clamp(y0.as_f32(), y1.as_f32())),
            )
        };

        let step = std::f32::consts::PI / SEGS as f32;
        let mut path = gpui::PathBuilder::fill();
        path.move_to(at(1., -std::f32::consts::FRAC_PI_2));
        for i in 0..SEGS {
            let t0 = -std::f32::consts::FRAC_PI_2 + step * i as f32;
            let t1 = t0 + step;
            let ctrl = at(1. / (step / 2.).cos(), (t0 + t1) / 2.);
            path.curve_to(at(1., t1), ctrl);
        }
        path.build().ok()
    };
    match shape {
        PowerlineShape::TriangleRight => tri(point(x0, y0), point(x1, ymid), point(x0, y1)),
        PowerlineShape::TriangleLeft => tri(point(x1, y0), point(x0, ymid), point(x1, y1)),
        PowerlineShape::SlantLowerLeft => tri(point(x0, y0), point(x1, y1), point(x0, y1)),
        PowerlineShape::SlantLowerRight => tri(point(x1, y0), point(x1, y1), point(x0, y1)),
        PowerlineShape::SlantUpperLeft => tri(point(x0, y0), point(x1, y0), point(x0, y1)),
        PowerlineShape::SlantUpperRight => tri(point(x0, y0), point(x1, y0), point(x1, y1)),
        PowerlineShape::HalfCircleRight => half_circle(x0, 1.),
        PowerlineShape::HalfCircleLeft => half_circle(x1, -1.),
    }
}

fn powerline_solid_edge(
    bounds: Bounds<Pixels>,
    shape: PowerlineShape,
    scale_factor: f32,
    fg_alpha: f32,
) -> Option<Bounds<Pixels>> {
    // Only opaque separators qualify: a translucent one would composite the
    // cover quad and the path on top of each other.
    if !fg_alpha.is_finite() || fg_alpha < 1. {
        return None;
    }
    let scale_factor = if scale_factor.is_finite() && scale_factor > 0. {
        scale_factor
    } else {
        1.
    };
    let physical_edge = shape.closing_edge_x(bounds).as_f32() * scale_factor;
    let physical_left = physical_edge.floor();
    let physical_right = physical_edge.ceil();
    if physical_left == physical_right {
        return None;
    }

    Some(Bounds::from_corners(
        point(px(physical_left / scale_factor), bounds.top()),
        point(px(physical_right / scale_factor), bounds.bottom()),
    ))
}

fn native_cell_residue(style: &GlyphStyle) -> Option<char> {
    // Special underlines are painted directly from the cell buffer, so a
    // shaped blank is only needed for decorations GPUI owns.
    (style.strikeout
        || matches!(
            style.underline,
            UnderlineKind::Single | UnderlineKind::Curly
        )
        || style.link_hover)
        .then_some(' ')
}

/// Where to paint a fitted icon, relative to its cell's top-left corner.
fn icon_offset(
    ink: Bounds<Pixels>,
    scale: f32,
    room: Size<Pixels>,
    centre_x: bool,
    ascent: Pixels,
    descent: Pixels,
) -> Point<Pixels> {
    let baseline = (room.height - ascent - descent) / 2. + ascent;
    let ink_top = baseline - (ink.origin.y + ink.size.height) * scale;
    let x = if centre_x {
        (room.width - ink.size.width * scale) / 2. - ink.origin.x * scale
    } else {
        px(0.)
            .min(room.width - (ink.origin.x + ink.size.width) * scale)
            .max(-ink.origin.x * scale)
    };
    point(x, (room.height - ink.size.height * scale) / 2. - ink_top)
}

/// The ink bounds of a segment's first glyph, relative to its pen position.
fn ink_bounds(
    cx: &App,
    shaped: &gpui::ShapedLine,
    text: &str,
    font_size: Pixels,
) -> Option<Bounds<Pixels>> {
    let font_id = shaped.runs.first()?.font_id;
    let c = text.chars().next()?;
    cached_ink_bounds(cx, font_id, font_size, c)
}

/// Whether a glyph should track the primary face's letter scale instead of
/// its own face's em box: plain symbols (`❯`, `‹`, digits, …) that a symbol
/// face draws full-em tall next to Latin text that is only cap-height. The
/// first char of a segment decides; combining-mark clusters start with their
/// base char, and alphabetic chars (Latin, CJK ideographs, kana) plus
/// CJK/fullwidth punctuation are exempt.
fn symbol_like(c: char) -> bool {
    !c.is_alphabetic() && !matches!(c, '\u{3000}'..='\u{303F}' | '\u{FF00}'..='\u{FFEF}')
}

/// Ink bounds of one glyph in one face, memoised per `(font_id, char)`.
fn cached_ink_bounds(
    cx: &App,
    font_id: gpui::FontId,
    font_size: Pixels,
    c: char,
) -> Option<Bounds<Pixels>> {
    INK_BOUNDS.with(|cache| {
        let hit = {
            let mut cache = cache.borrow_mut();
            if cache.0 != font_size {
                cache.0 = font_size;
                cache.1.clear();
            }
            if cache.1.len() > 32_768 {
                cache.1.clear();
            }
            cache.1.get(&(font_id, c)).copied()
        };
        if let Some(extent) = hit {
            return extent;
        }
        let bounds = cx
            .text_system()
            .typographic_bounds(font_id, font_size, c)
            .ok();
        cache.borrow_mut().1.insert((font_id, c), bounds);
        bounds
    })
}

fn run_drift(indices: impl IntoIterator<Item = usize>) -> Option<usize> {
    indices
        .into_iter()
        .enumerate()
        .find_map(|(ordinal, index)| (index > ordinal).then_some(index))
}

#[derive(Debug, PartialEq)]
enum RunStep {
    Drift { at: usize, len: usize },
    Paint { col: usize, at: usize, len: usize },
}

fn paint_run(start: usize, len: usize, mut step: impl FnMut(RunStep) -> Option<usize>) {
    let mut col = start;
    let mut at = 0;
    loop {
        match step(RunStep::Drift { at, len: len - at }) {
            None => {
                step(RunStep::Paint {
                    col,
                    at,
                    len: len - at,
                });
                return;
            }
            Some(drift) => {
                step(RunStep::Paint {
                    col,
                    at,
                    len: drift,
                });
                col += drift;
                at += drift;
            }
        }
    }
}

fn shape_piece(
    window: &mut Window,
    run_buf: &mut [TextRun; 1],
    text: &SharedString,
    at: usize,
    len: usize,
    font_size: Pixels,
    force_width: Option<Pixels>,
) -> gpui::ShapedLine {
    let piece = if at == 0 && len == text.len() {
        text.clone()
    } else {
        SharedString::from(text[at..at + len].to_string())
    };
    run_buf[0].len = piece.len();
    window
        .text_system()
        .shape_line(piece, font_size, run_buf, force_width)
}

fn ink_covers_segment(ink: Option<Pixels>, text: &str) -> bool {
    ink.is_some() && text.chars().nth(1).is_none()
}

fn has_room_after(row: &[RenderCell], start: usize, cells: usize) -> bool {
    match row.get(start + cells) {
        None => true,
        Some(next) => {
            is_blank(next)
                && !next.draw_bg
                && !next.selected
                && !GlyphStyle::of(next).draws_on_blanks()
        }
    }
}

fn segment_has_room_after(row: &[RenderCell], start: usize, cells: usize, icon: bool) -> bool {
    if icon {
        lends_to_icon(row, start, cells)
    } else {
        has_room_after(row, start, cells)
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_glyphs(
    window: &mut Window,
    cx: &mut App,
    geom: &CellGeom,
    buf: &[RenderCell],
    font_size: Pixels,
    base_font: &Font,
    bold_font: Option<&Font>,
    italic_font: Option<&Font>,
    render_bold: bool,
) {
    let faces = [
        build_font(base_font, false, false),
        build_font(bold_font.unwrap_or(base_font), true, false),
        build_font(italic_font.unwrap_or(base_font), false, true),
        build_font(bold_font.unwrap_or(base_font), true, true),
    ];

    // Resolved only once an icon asks, so a pane without one pays nothing.
    let mut primary_ids: [Option<gpui::FontId>; 4] = [None; 4];

    let run_buf = &mut [TextRun {
        len: 0,
        font: base_font.clone(),
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }];

    for row in 0..geom.rows {
        let row_base = row * geom.cols;
        let y = geom.origin.y + geom.line_height * (row as f32);
        let row_cells = &buf[row_base..row_base + geom.cols];

        for seg in segment_row(row_cells) {
            // A `Run` is one glyph per cell in the main font. The rest can
            // carry a glyph from a fallback face wider than the cells it was
            // handed.
            let run = matches!(seg, RowSeg::Run { .. });
            let (start, cells, text, force_width, solo) = match seg {
                RowSeg::Run { start, cells, text } => (
                    start,
                    cells,
                    SharedString::from(text),
                    Some(geom.cell_width),
                    false,
                ),
                RowSeg::Wide { start, cells, text } => {
                    (start, cells, text, Some(geom.cell_width * 2.), false)
                }
                RowSeg::Solo { col } => {
                    let cell = &buf[row_base + col];
                    let cell_bounds = Bounds::new(
                        point(geom.origin.x + geom.cell_width * (col as f32), y),
                        size(geom.cell_width, geom.line_height),
                    );
                    let native = if let Some(shape) = PowerlineShape::of(cell.c) {
                        let fg = GlyphStyle::of(cell).fg;
                        if let Some(edge) =
                            powerline_solid_edge(cell_bounds, shape, window.scale_factor(), fg.a)
                        {
                            window.paint_quad(fill(edge, fg));
                        }
                        if let Some(path) = powerline_path(cell_bounds, shape) {
                            window.paint_path(path, fg);
                        }
                        true
                    } else if matches!(cell.c, '\u{2500}'..='\u{259F}' | '\u{2800}'..='\u{28FF}') {
                        let fg = GlyphStyle::of(cell).fg;
                        let mut quads = Vec::new();
                        crate::box_drawing::emit_procedural_cell_quads(
                            cell.c,
                            cell_bounds.origin.x.as_f32(),
                            cell_bounds.origin.y.as_f32(),
                            (cell_bounds.origin.x + cell_bounds.size.width).as_f32(),
                            (cell_bounds.origin.y + cell_bounds.size.height).as_f32(),
                            geom.cell_width.as_f32(),
                            window.scale_factor(),
                            fg,
                            &mut quads,
                        );
                        for quad in quads {
                            window.paint_quad(quad);
                        }
                        true
                    } else {
                        false
                    };
                    if !native {
                        (col, 1, char_string(cell.c), None, true)
                    } else {
                        match native_cell_residue(&GlyphStyle::of(cell)) {
                            None => continue,
                            Some(c) => (col, 1, char_string(c), None, false),
                        }
                    }
                }
                RowSeg::Cluster {
                    col,
                    cells,
                    text,
                    wide_base,
                } => (
                    col,
                    cells,
                    SharedString::from(text),
                    (cells == 2).then(|| geom.cell_width * if wide_base { 2. } else { 1. }),
                    cells == 1,
                ),
            };

            let style = GlyphStyle::of(&buf[row_base + start]);
            let bold = style.bold && render_bold;
            let face_ix = (bold as usize) | ((style.italic as usize) << 1);
            run_buf[0] = TextRun {
                len: text.len(),
                font: faces[face_ix].clone(),
                color: style.fg,
                background_color: None,
                underline: style.underline_style(),
                strikethrough: style.strikethrough_style(),
            };

            let x = geom.origin.x + geom.cell_width * (start as f32);

            if run {
                paint_run(start, text.len(), |step| match step {
                    RunStep::Drift { at, len } => {
                        let shaped =
                            shape_piece(window, run_buf, &text, at, len, font_size, force_width);
                        run_drift(
                            shaped
                                .runs
                                .iter()
                                .flat_map(|run| run.glyphs.iter().map(|glyph| glyph.index)),
                        )
                    }
                    RunStep::Paint { col, at, len } => {
                        let shaped =
                            shape_piece(window, run_buf, &text, at, len, font_size, force_width);
                        let x = geom.origin.x + geom.cell_width * (col as f32);
                        let clip = Bounds::new(
                            point(x, y),
                            size(geom.cell_width * len as f32, geom.line_height),
                        );
                        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                            _ = shaped.paint(
                                point(x, y),
                                geom.line_height,
                                TextAlign::Left,
                                None,
                                window,
                                cx,
                            );
                        });
                        None
                    }
                });
                continue;
            }

            let mut shaped =
                window
                    .text_system()
                    .shape_line(text.clone(), font_size, run_buf, force_width);
            // Measured before the budget is set, because how far a solo glyph
            // may reach turns on whether its ink is known at all.
            let bounds = ink_bounds(cx, &shaped, &text, font_size);
            let ink = bounds.map(|bounds| bounds.origin.x + bounds.size.width);
            let measured = ink_covers_segment(ink, &text);
            let is_icon = measured && text.chars().next().is_some_and(is_icon);
            let room_after = segment_has_room_after(row_cells, start, cells, is_icon);
            let budget = seg_budget(solo, measured, cells, room_after, geom.cell_width);
            let mut origin = point(x, y);
            let mut clip_width = budget;
            if let (Some(ink), Some(bounds)) = (ink, bounds) {
                // Fit fallback icons to the primary's metrics; primary icons
                // keep their native size and may spill into a compatible blank.
                let from_fallback = shaped.runs.first().is_some_and(|run| {
                    run.font_id
                        != *primary_ids[face_ix].get_or_insert_with(|| {
                            window.text_system().resolve_font(&faces[face_ix])
                        })
                });
                let icon = INK_BOUNDS_ARE_INK && is_icon && from_fallback;
                let symbol = INK_BOUNDS_ARE_INK
                    && text.chars().next().is_some_and(symbol_like);
                let line_cap = font_size.min(geom.line_height);
                // Icons and plain symbols track the primary face's letter
                // scale (the ink height of `M`): a Font Awesome folder is
                // em-sized and a symbol face draws `❯` to its full em box,
                // both dwarfing cap-height text. Letters and CJK keep the
                // em-height cap, and only shrinks happen.
                let cap = if icon || symbol {
                    let primary_id = *primary_ids[face_ix].get_or_insert_with(|| {
                        window.text_system().resolve_font(&faces[face_ix])
                    });
                    cached_ink_bounds(cx, primary_id, font_size, 'M')
                        .map(|m| m.size.height)
                        .unwrap_or(font_size * 0.7)
                        .min(line_cap)
                } else {
                    line_cap
                };
                let (scale, room) = if icon {
                    // Fit fallback icons to the primary's letter scale; a
                    // lending blank may widen the room but must not balloon
                    // the glyph into a blob.
                    let (scale, spans) =
                        icon_fit(bounds, geom.cell_width, cells, room_after, cap);
                    let room = size(geom.cell_width * spans as f32, geom.line_height);
                    (scale, Some((room, spans == cells)))
                } else {
                    let height_cap = if INK_BOUNDS_ARE_INK && (from_fallback || symbol) {
                        fit_height_scale(bounds.size.height, cap)
                    } else {
                        1.
                    };
                    (fit_scale(ink, budget).min(height_cap), None)
                };
                if scale != 1. {
                    shaped = window.text_system().shape_line(
                        text.clone(),
                        font_size * scale,
                        run_buf,
                        force_width,
                    );
                }
                if let Some((room, centre_x)) = room {
                    origin +=
                        icon_offset(bounds, scale, room, centre_x, shaped.ascent, shaped.descent);
                    clip_width = room.width;
                }
            }

            let clip = Bounds::new(point(x, y), size(clip_width, geom.line_height));
            window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                _ = shaped.paint(origin, geom.line_height, TextAlign::Left, None, window, cx);
            });
        }
    }
}

/// Paint the Metro cursor: a lowered, vertically centred shape filled with
/// the theme caret at `0xe8` alpha so the glyph underneath still reads. An
/// unfocused pane (or a program-requested hollow block) is drawn as an
/// outline in the full-strength caret colour.
#[allow(clippy::too_many_arguments)]
fn paint_cursor(
    window: &mut Window,
    geom: &CellGeom,
    cursor: Option<(usize, usize, CursorStyle)>,
    focused: bool,
    cursor_visible: bool,
    cursor_h: Pixels,
    cursor_fill: Hsla,
    caret: Hsla,
) {
    let Some((row, col, style)) = cursor else {
        return;
    };
    let row_rect = geom.cell_rect(row, col, 1);
    // Lowered Metro cursor: `cursor_h` tall, centred in the row.
    let y = row_rect.origin.y + (geom.line_height - cursor_h) * 0.5;
    let rect = Bounds::new(
        point(row_rect.origin.x, y),
        size(row_rect.size.width, cursor_h),
    );
    if !focused || style == CursorStyle::HollowBlock {
        window.paint_quad(outline(rect, caret, BorderStyle::Solid));
        return;
    }
    if !cursor_visible {
        return;
    }
    match style {
        CursorStyle::Block => window.paint_quad(fill(rect, cursor_fill)),
        CursorStyle::HollowBlock => unreachable!("handled above"),
        CursorStyle::Bar => {
            let bar = Bounds::new(rect.origin, size(px(2.0), cursor_h));
            window.paint_quad(fill(bar, cursor_fill));
        }
        CursorStyle::Underline => {
            let line = Bounds::new(
                point(rect.origin.x, rect.origin.y + cursor_h - px(2.0)),
                size(rect.size.width, px(2.0)),
            );
            window.paint_quad(fill(line, cursor_fill));
        }
    }
}

/// Blend the overlay colours (washes, caret and the default fg/bg) toward the
/// dimmed pane's under-colour, mirroring tty7's `PaintColors::dimmed`.
fn dim_colors(mut colors: PaintColors, dim: f32, under: Rgba) -> PaintColors {
    colors.default_fg = blend_toward(colors.default_fg, dim, under);
    colors.default_bg = blend_toward(colors.default_bg, dim, under);
    colors.caret = blend_toward(colors.caret, dim, under);
    colors.selection_bg = blend_toward(colors.selection_bg, dim, under);
    colors.selection_match_bg = blend_toward(colors.selection_match_bg, dim, under);
    colors.match_bg = blend_toward(colors.match_bg, dim, under);
    colors.current_match_bg = blend_toward(colors.current_match_bg, dim, under);
    colors
}

/// Blends `c` toward `under` in RGB space, keeping `c`'s own alpha.
fn blend_toward(c: Hsla, dim: f32, under: Rgba) -> Hsla {
    let c = Rgba::from(c);
    Rgba {
        r: dim * c.r + (1. - dim) * under.r,
        g: dim * c.g + (1. - dim) * under.g,
        b: dim * c.b + (1. - dim) * under.b,
        a: c.a,
    }
    .into()
}

fn dim_cell(mut cell: RenderCell, dim: f32, under: Rgba) -> RenderCell {
    cell.fg = blend_toward(cell.fg, dim, under);
    cell.bg = blend_toward(cell.bg, dim, under);
    if let Some(underline) = cell.underline_color.as_mut() {
        *underline = blend_toward(*underline, dim, under);
    }
    cell
}

fn preedit_has_ink(marked: &str) -> bool {
    marked
        .chars()
        .any(|c| !c.is_whitespace() && !c.is_control())
}

/// Top-left pixel of cell `(row, col)` for text drawn over the grid.
fn ghost_text_origin(geom: &CellGeom, row: usize, col: usize) -> Point<Pixels> {
    point(
        geom.origin.x + geom.cell_width * (col as f32),
        geom.origin.y + geom.line_height * (row as f32),
    )
}

/// Paint the inline ghost suggestion as one dim run at the prompt cursor.
///
/// Unlike [`paint_marked`] this paints no background quad, so the terminal's
/// own background shows through behind the suggestion.
fn paint_ghost(
    window: &mut Window,
    cx: &mut App,
    geom: &CellGeom,
    ghost: &GhostGlyphs,
    font_size: Pixels,
    base_font: &Font,
    dim: Hsla,
) {
    if ghost.row >= geom.rows || ghost.col >= geom.cols {
        return;
    }
    let origin = ghost_text_origin(geom, ghost.row, ghost.col);
    let run = TextRun {
        len: ghost.text.len(),
        font: base_font.clone(),
        color: dim,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window.text_system().shape_line(
        SharedString::from(ghost.text.as_str()),
        font_size,
        &[run],
        None,
    );
    _ = shaped.paint(origin, geom.line_height, TextAlign::Left, None, window, cx);
}

#[allow(clippy::too_many_arguments)]
fn paint_marked(
    window: &mut Window,
    cx: &mut App,
    geom: &CellGeom,
    cursor: Option<(usize, usize)>,
    marked: &str,
    font_size: Pixels,
    base_font: &Font,
    default_fg: Hsla,
    default_bg: Hsla,
) {
    if !preedit_has_ink(marked) {
        return;
    }
    let Some((row, col)) = cursor else {
        return;
    };
    let x = geom.origin.x + geom.cell_width * (col as f32);
    let y = geom.origin.y + geom.line_height * (row as f32);
    let run = TextRun {
        len: marked.len(),
        font: base_font.clone(),
        color: default_fg,
        background_color: None,
        underline: Some(gpui::UnderlineStyle {
            thickness: px(1.),
            color: Some(default_fg),
            wavy: false,
        }),
        strikethrough: None,
    };
    let shaped = window.text_system().shape_line(
        SharedString::from(marked.to_owned()),
        font_size,
        &[run],
        None,
    );
    let bg_rect = Bounds::new(point(x, y), size(shaped.width, geom.line_height));
    window.paint_quad(fill(bg_rect, default_bg));
    _ = shaped.paint(
        point(x, y),
        geom.line_height,
        TextAlign::Left,
        None,
        window,
        cx,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::px;

    #[test]
    fn symbol_like_separates_symbols_from_letters_and_cjk() {
        assert!(symbol_like('\u{276F}')); // ❯
        assert!(symbol_like('\u{203A}')); // ›
        assert!(symbol_like('1'));
        assert!(!symbol_like('e'));
        assert!(!symbol_like('\u{4E2D}')); // 中
        assert!(!symbol_like('\u{3001}')); // 、 CJK punctuation
        assert!(!symbol_like('\u{FF01}')); // ！ fullwidth
    }

    fn geom() -> CellGeom {
        CellGeom {
            origin: point(px(10.), px(20.)),
            cell_width: px(8.),
            line_height: px(18.),
            cols: 4,
            rows: 3,
        }
    }

    #[test]
    fn pos_to_cell_maps_origin_to_the_first_cell() {
        assert_eq!(geom().pos_to_cell(point(px(10.), px(20.))), (0, 0, true));
    }

    #[test]
    fn pos_to_cell_clamps_negative_coordinates_to_the_first_cell() {
        assert_eq!(geom().pos_to_cell(point(px(-50.), px(-50.))), (0, 0, true));
    }

    #[test]
    fn pos_to_cell_clamps_past_the_bottom_right_corner() {
        assert_eq!(geom().pos_to_cell(point(px(500.), px(500.))), (3, 2, true));
    }

    #[test]
    fn pos_to_cell_uses_the_left_half_of_a_cell() {
        let g = geom();
        assert_eq!(g.pos_to_cell(point(px(14.), px(20.))), (0, 0, true));
        assert_eq!(g.pos_to_cell(point(px(14.1), px(20.))), (0, 0, false));
    }

    #[test]
    fn pos_to_cell_maps_the_last_cell_interior() {
        let g = geom();
        assert_eq!(g.pos_to_cell(point(px(35.), px(65.))), (3, 2, true));
    }

    #[test]
    fn cell_rect_maps_grid_coordinates_to_pixels() {
        let g = geom();
        assert_eq!(
            g.cell_rect(1, 2, 2),
            Bounds::new(point(px(26.), px(38.)), size(px(16.), px(18.)))
        );
    }

    #[test]
    fn ghost_text_origin_maps_cell_to_pixels() {
        let g = CellGeom {
            origin: point(px(10.), px(20.)),
            cell_width: px(8.),
            line_height: px(18.),
            cols: 40,
            rows: 5,
        };
        assert_eq!(
            ghost_text_origin(&g, 2, 3),
            point(px(10. + 8. * 3.), px(20. + 18. * 2.))
        );
    }
}
