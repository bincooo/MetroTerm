//! Terminal rendering kernel ported from tty7.

use gpui::{Font, Hsla, Pixels, Rgba};
use metroterm_vt::SharedTerm;

use self::cell::{CursorStyle, RowOverlay};
use self::colors::PaintColors;

pub mod cell;
pub mod colors;
pub mod element;
pub mod glyph;
pub mod images;
pub mod input;

/// A grey ghost suggestion painted after the typed input line.
///
/// `row`/`col` are viewport cell coordinates of the cursor, and `text` is the
/// history suffix to draw there.
#[derive(Clone, Debug, PartialEq)]
pub struct GhostGlyphs {
    pub row: usize,
    pub col: usize,
    pub text: String,
}

/// Everything one frame of the ported renderer needs.
///
/// Built once per frame by `TerminalView::render_frame` and consumed by
/// `element::TerminalElement`. `overlays` carries selection, search and
/// keyword colouring so the painter does not depend on the view's snapshot
/// internals.
pub struct RenderFrame {
    pub font: Font,
    pub font_bold: Option<Font>,
    pub font_italic: Option<Font>,
    pub font_size: Pixels,
    pub line_height: Pixels,
    pub cell_width: Pixels,
    /// Height of the lowered Metro cursor, vertically centred in the row.
    pub cursor_h: Pixels,
    /// Caret fill for a focused block/bar/underline cursor (alpha 0xe8).
    pub cursor_fill: Hsla,
    /// Preference override for the cursor shape; `None` follows DECSCUSR.
    pub cursor_style_override: Option<CursorStyle>,
    /// Whether this pane is active even without window focus (blink/cursor).
    pub active_for_blink: bool,
    pub colors: PaintColors,
    pub term: SharedTerm,
    pub overlays: Vec<RowOverlay>,
    pub rows: usize,
    pub cols: usize,
    pub dim: f32,
    pub under: Rgba,
    pub must_block: bool,
    pub marked_text: String,
    pub cursor_visible: bool,
    pub focused: bool,
    /// Render BOLD cell runs with the bold face.
    pub render_bold: bool,
    /// Terminal-area background alpha (255 = opaque) applied to explicit cell
    /// backgrounds.
    pub background_alpha: u8,
    /// Viewport rows highlighted as the picked line, if any.
    pub picked_rows: Option<(usize, usize)>,
    pub picked_row_bg: Hsla,
    /// Placed images for this frame, with the layer they belong to. Each entry
    /// is `(layer, destination, texture_rect, texture)`: `destination` is the
    /// on-screen rectangle, while `texture_rect` is the rectangle the whole
    /// texture would occupy (letting a placement show only a cropped `source_*`
    /// region of a shared texture, as Unicode placeholders do). The element
    /// fills these once it knows the laid-out [`element::CellGeom`] and paints
    /// each layer at the same point in the pass as the legacy canvas.
    pub images: Vec<images::ImagePlacement>,
    /// Inline ghost suggestion painted after the typed prompt input line.
    pub ghost: Option<GhostGlyphs>,
}
