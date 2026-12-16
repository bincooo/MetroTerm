use super::{MAX_DIMENSION, MAX_ENCODED_BYTES, MAX_PIXELS, MediaError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SixelImage {
    pub width: u32,
    pub height: u32,
    /// Unpremultiplied RGBA8 in row-major order.
    pub rgba: Vec<u8>,
}

/// Decode a complete 7-bit DCS SIXEL including `ESC P` and `ESC \`.
/// The patched decoder enforces canvas and overpainting-work limits internally,
/// before any untrusted size or repetition can trigger a large allocation.
pub fn decode_sixel(wire: &[u8]) -> Result<SixelImage, MediaError> {
    decode_sixel_with(&mut icy_sixel::SixelDecoder::new(), wire)
}

pub(crate) fn decode_sixel_with(
    decoder: &mut icy_sixel::SixelDecoder,
    wire: &[u8],
) -> Result<SixelImage, MediaError> {
    if wire.len() > MAX_ENCODED_BYTES {
        return Err(MediaError::TooLarge);
    }
    if !wire.starts_with(b"\x1bP") || !wire.ends_with(b"\x1b\\") {
        return Err(MediaError::Malformed);
    }
    let image = decoder.decode(wire).map_err(|_| MediaError::Malformed)?;
    let width = u32::try_from(image.width).map_err(|_| MediaError::TooLarge)?;
    let height = u32::try_from(image.height).map_err(|_| MediaError::TooLarge)?;
    if width == 0
        || height == 0
        || width > MAX_DIMENSION
        || height > MAX_DIMENSION
        || u64::from(width) * u64::from(height) > MAX_PIXELS
    {
        return Err(MediaError::TooLarge);
    }
    Ok(SixelImage {
        width,
        height,
        rgba: image.pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decodes_palette_repeat_and_transparent_pixels() {
        let image = decode_sixel(b"\x1bP0;1q#1;2;100;0;0!3@\x1b\\").unwrap();
        assert_eq!((image.width, image.height), (3, 6));
        assert_eq!(&image.rgba[..4], &[255, 0, 0, 255]);
        assert_eq!(&image.rgba[12..16], &[0, 0, 0, 0]);
    }
    #[test]
    fn rejects_dimension_and_overpainting_bombs() {
        assert!(decode_sixel(b"\x1bPq\"1;1;5000;5000~\x1b\\").is_err());
        assert!(decode_sixel(b"\x1bPq!65535~\x1b\\").is_err());
        let mut input = b"\x1bPq".to_vec();
        for _ in 0..1400 {
            input.extend_from_slice(b"!4096~$");
        }
        input.extend_from_slice(b"\x1b\\");
        assert!(decode_sixel(&input).is_err());
    }
}
