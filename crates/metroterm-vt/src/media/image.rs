//! Engine-independent image data carried by terminal frames.
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VtImageLayer {
    BelowBackground,
    BelowText,
    AboveText,
}

#[derive(PartialEq, Eq)]
pub struct VtImagePixels {
    pub generation: u64,
    pub width: u32,
    pub height: u32,
    /// BGRA8 for GPUI's image atlas.
    pub bgra: Box<[u8]>,
}

impl std::fmt::Debug for VtImagePixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VtImagePixels")
            .field("generation", &self.generation)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("byte_len", &self.bgra.len())
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VtImage {
    pub pixels: Arc<VtImagePixels>,
    pub layer: VtImageLayer,
    pub viewport_col: i32,
    pub viewport_row: i32,
    pub cell_offset_x: u32,
    pub cell_offset_y: u32,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub source_x: u32,
    pub source_y: u32,
    pub source_width: u32,
    pub source_height: u32,
}
