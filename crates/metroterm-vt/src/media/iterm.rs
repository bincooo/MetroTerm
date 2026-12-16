use super::{MAX_DECODER_ALLOC, MAX_DIMENSION, MAX_ENCODED_BYTES, MAX_PIXELS, MediaError};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use image::{ImageFormat, ImageReader, Limits};
use std::io::Cursor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dimension {
    Auto,
    Cells(u32),
    Pixels(u32),
    Percent(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineOptions {
    pub width: Dimension,
    pub height: Dimension,
    pub preserve_aspect_ratio: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineImage {
    pub width: u32,
    pub height: u32,
    /// Unpremultiplied RGBA8 in row-major order.
    pub rgba: Vec<u8>,
    pub options: InlineOptions,
}

fn dimension(raw: &str) -> Result<Dimension, MediaError> {
    if raw == "auto" {
        return Ok(Dimension::Auto);
    }
    let (digits, kind, max) = if let Some(s) = raw.strip_suffix("px") {
        (s, 0, MAX_DIMENSION)
    } else if let Some(s) = raw.strip_suffix('%') {
        (s, 1, 400)
    } else {
        (raw, 2, 4096)
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(MediaError::Malformed);
    }
    let n = digits.parse::<u32>().map_err(|_| MediaError::TooLarge)?;
    if n == 0 || n > max {
        return Err(MediaError::TooLarge);
    }
    Ok(match kind {
        0 => Dimension::Pixels(n),
        1 => Dimension::Percent(n),
        _ => Dimension::Cells(n),
    })
}

fn flag(value: &str) -> Result<bool, MediaError> {
    match value {
        "1" => Ok(true),
        "0" => Ok(false),
        _ => Err(MediaError::Malformed),
    }
}

/// Decode the `File=...:base64` body of an OSC 1337 image command.
/// Only `inline=1` is accepted; no file download, multipart or animation is
/// performed. PNG/JPEG/GIF decode to a single frame. Input, dimensions, pixel
/// count are capped before decompression. Decoder allocation limits are
/// requested but the image crate does not strictly enforce them for all formats.
pub fn decode_inline(body: &[u8]) -> Result<InlineImage, MediaError> {
    if body.len() > MAX_ENCODED_BYTES {
        return Err(MediaError::TooLarge);
    }
    let body = std::str::from_utf8(body).map_err(|_| MediaError::Malformed)?;
    let (header, payload) = body
        .strip_prefix("File=")
        .ok_or(MediaError::Malformed)?
        .split_once(':')
        .ok_or(MediaError::Malformed)?;
    if header.len() > 2048 || payload.is_empty() {
        return Err(MediaError::Malformed);
    }
    let mut inline = None;
    let mut width = None;
    let mut height = None;
    let mut aspect = None;
    let mut declared_size = None;
    for arg in header.split(';').filter(|s| !s.is_empty()) {
        let (key, value) = arg.split_once('=').ok_or(MediaError::Malformed)?;
        match key {
            "inline" if inline.is_none() => inline = Some(flag(value)?),
            "width" if width.is_none() => width = Some(dimension(value)?),
            "height" if height.is_none() => height = Some(dimension(value)?),
            "preserveAspectRatio" if aspect.is_none() => aspect = Some(flag(value)?),
            "size" if declared_size.is_none() => {
                if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(MediaError::Malformed);
                }
                let n = value.parse::<usize>().map_err(|_| MediaError::TooLarge)?;
                if n > MAX_ENCODED_BYTES * 3 / 4 {
                    return Err(MediaError::TooLarge);
                }
                declared_size = Some(n);
            }
            "inline" | "width" | "height" | "preserveAspectRatio" | "size" => {
                return Err(MediaError::Malformed);
            }
            // Filenames and unrecognized metadata are never used or interpreted.
            _ => {}
        }
    }
    if inline != Some(true) {
        return Err(MediaError::Unsupported);
    }
    let data = STANDARD
        .decode(payload)
        .or_else(|_| STANDARD_NO_PAD.decode(payload))
        .map_err(|_| MediaError::Malformed)?;
    if data.len() > MAX_ENCODED_BYTES * 3 / 4 {
        return Err(MediaError::TooLarge);
    }
    if declared_size.is_some_and(|size| data.len() > size) {
        return Err(MediaError::Malformed);
    }
    let new_reader = || -> Result<ImageReader<Cursor<&[u8]>>, MediaError> {
        let mut reader = ImageReader::new(Cursor::new(data.as_slice()))
            .with_guessed_format()
            .map_err(|_| MediaError::Malformed)?;
        if !matches!(
            reader.format(),
            Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif)
        ) {
            return Err(MediaError::Unsupported);
        }
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_DIMENSION);
        limits.max_image_height = Some(MAX_DIMENSION);
        limits.max_alloc = Some(MAX_DECODER_ALLOC);
        reader.limits(limits);
        Ok(reader)
    };
    let (w, h) = new_reader()?
        .into_dimensions()
        .map_err(|_| MediaError::Malformed)?;
    if w == 0
        || h == 0
        || w > MAX_DIMENSION
        || h > MAX_DIMENSION
        || u64::from(w) * u64::from(h) > MAX_PIXELS
    {
        return Err(MediaError::TooLarge);
    }
    let decoded = new_reader()?
        .decode()
        .map_err(|_| MediaError::Malformed)?
        .to_rgba8();
    if decoded.width() != w || decoded.height() != h {
        return Err(MediaError::Malformed);
    }
    Ok(InlineImage {
        width: w,
        height: h,
        rgba: decoded.into_raw(),
        options: InlineOptions {
            width: width.unwrap_or(Dimension::Auto),
            height: height.unwrap_or(Dimension::Auto),
            preserve_aspect_ratio: aspect.unwrap_or(true),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
    #[test]
    fn decodes_image_and_validates_options() {
        let image = decode_inline(
            format!("File=inline=1;width=20;height=33%;preserveAspectRatio=0:{PNG}").as_bytes(),
        )
        .unwrap();
        assert_eq!((image.width, image.height, image.rgba.len()), (1, 1, 4));
        assert_eq!(&image.rgba, &[255, 0, 0, 255]);
        assert!(
            decode_inline(format!("File=inline=1:{}", PNG.trim_end_matches('=')).as_bytes())
                .is_ok()
        );
        assert_eq!(
            image.options,
            InlineOptions {
                width: Dimension::Cells(20),
                height: Dimension::Percent(33),
                preserve_aspect_ratio: false
            }
        );
    }
    #[test]
    fn jpeg_gif_and_dimension_bombs() {
        let pixels = image::RgbImage::from_pixel(4, 4, image::Rgb([255, 0, 0]));
        for format in [ImageFormat::Jpeg, ImageFormat::Gif] {
            let mut file = Cursor::new(Vec::new());
            image::DynamicImage::ImageRgb8(pixels.clone())
                .write_to(&mut file, format)
                .unwrap();
            let payload = STANDARD.encode(file.into_inner());
            let decoded = decode_inline(format!("File=inline=1:{payload}").as_bytes()).unwrap();
            assert_eq!(
                (decoded.width, decoded.height, decoded.rgba.len()),
                (4, 4, 64)
            );
        }
        let huge = "iVBORw0KGgoAAAANSUhEUgAAC7gAAAfQCAYAAABSEhI6AAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
        assert_eq!(
            decode_inline(format!("File=inline=1:{huge}").as_bytes()),
            Err(MediaError::TooLarge)
        );
    }

    #[test]
    fn rejects_downloads_malformed_and_oversize_before_decode() {
        assert_eq!(
            decode_inline(format!("File=size=1:{PNG}").as_bytes()),
            Err(MediaError::Unsupported)
        );
        assert_eq!(
            decode_inline(format!("File=inline=1;inline=1:{PNG}").as_bytes()),
            Err(MediaError::Malformed)
        );
        assert_eq!(
            decode_inline(format!("File=inline=1;size=1:{PNG}").as_bytes()),
            Err(MediaError::Malformed)
        );
        let actual = STANDARD.decode(PNG).unwrap().len();
        assert!(decode_inline(format!("File=inline=1;size={actual}:{PNG}").as_bytes()).is_ok());
        assert_eq!(
            decode_inline(format!("File=inline=1;width=999999px:{PNG}").as_bytes()),
            Err(MediaError::TooLarge)
        );
        assert_eq!(
            decode_inline(b"File=inline=1:!!!"),
            Err(MediaError::Malformed)
        );
        assert_eq!(
            decode_inline(format!("File=inline=1:{}", "A".repeat(MAX_ENCODED_BYTES)).as_bytes()),
            Err(MediaError::TooLarge)
        );
    }
}
