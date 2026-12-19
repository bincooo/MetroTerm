//! Bounded codecs for untrusted terminal image sequences.
//!
//! Bounded inline image codecs. Kitty file transfers read regular local files
//! within a strict size budget; shared-memory and temporary-file access are
//! disabled.
mod control;
mod framer;
mod image;
mod iterm;
mod kitty;
mod sixel;
mod translate;
pub(crate) use control::GraphicsControls;
pub use framer::{Frame, ImageFramer, ImageProtocol};
pub use image::{VtImage, VtImageLayer, VtImagePixels};
pub use iterm::{Dimension, InlineImage, InlineOptions, decode_inline};
pub(crate) use kitty::{
    GateResult, Header as KittyHeader, KittyGate, decode_payload as kitty_decode_payload,
    placeholder_diacritic_index, reply as kitty_reply, unsupported,
};
pub(crate) use translate::{PreparedImage, prepare};

pub(super) use sixel::decode_sixel_with;
pub use sixel::{SixelImage, decode_sixel};

/// Maximum wire payload for one image (base64 is included in this limit).
pub const MAX_ENCODED_BYTES: usize = 24 * 1024 * 1024;
/// Maximum width and height of an individual decoded image.
pub const MAX_DIMENSION: u32 = 4096;
/// The RGBA output is bounded to 16 MiB, irrespective of compression ratio.
pub const MAX_PIXELS: u64 = 4 * 1024 * 1024;
/// Requested decoder-allocation budget (the `image` crate documents this as
/// non-strict for some decoders; format and dimension checks are also applied).
pub const MAX_DECODER_ALLOC: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaError {
    TooLarge,
    Malformed,
    Unsupported,
}
