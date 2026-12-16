//! Decode and scale inline images under strict per-image limits.
use super::{
    Dimension, ImageProtocol, InlineOptions, MAX_DIMENSION, MAX_PIXELS, decode_inline,
    decode_sixel_with,
};
use crate::TerminalGridSize;

pub(crate) struct PreparedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub rows: u16,
}

fn requested(dim: Dimension, cell: u32, viewport: u32) -> Option<f64> {
    match dim {
        Dimension::Auto => None,
        Dimension::Cells(n) => Some(f64::from(n) * f64::from(cell)),
        Dimension::Pixels(n) => Some(f64::from(n)),
        Dimension::Percent(n) => Some(f64::from(n) * f64::from(viewport) / 100.0),
    }
}

pub(crate) fn prepare(
    protocol: ImageProtocol,
    mut data: Vec<u8>,
    sixel: &mut icy_sixel::SixelDecoder,
    size: TerminalGridSize,
    cursor_x: u16,
) -> Option<PreparedImage> {
    let (source_w, source_h, rgba, options) = match protocol {
        ImageProtocol::Iterm => {
            let image = decode_inline(&data).ok()?;
            (image.width, image.height, image.rgba, image.options)
        }
        ImageProtocol::Kitty => return None,
        ImageProtocol::Sixel => {
            data.extend_from_slice(b"\x1b\\");
            let image = decode_sixel_with(sixel, &data).ok()?;
            (
                image.width,
                image.height,
                image.rgba,
                InlineOptions {
                    width: Dimension::Auto,
                    height: Dimension::Auto,
                    preserve_aspect_ratio: true,
                },
            )
        }
    };
    let cell_w = u32::from(size.cell_width_px.max(1));
    let cell_h = u32::from(size.cell_height_px.max(1));
    let viewport_w = u32::from(size.cols) * cell_w;
    let viewport_h = u32::from(size.rows) * cell_h;
    let max_w = u32::from(size.cols.saturating_sub(cursor_x).max(1))
        .saturating_mul(cell_w)
        .min(MAX_DIMENSION);
    let max_h = viewport_h.clamp(1, MAX_DIMENSION);
    let natural = f64::from(source_w) / f64::from(source_h);
    let w = requested(options.width, cell_w, viewport_w);
    let h = requested(options.height, cell_h, viewport_h);
    let (mut w, mut h) = match (w, h) {
        (None, None) => (f64::from(source_w), f64::from(source_h)),
        (Some(w), None) => (w, w / natural),
        (None, Some(h)) => (h * natural, h),
        (Some(w), Some(h)) if options.preserve_aspect_ratio => {
            let factor = (w / f64::from(source_w)).min(h / f64::from(source_h));
            (f64::from(source_w) * factor, f64::from(source_h) * factor)
        }
        (Some(w), Some(h)) => (w, h),
    };
    if options.preserve_aspect_ratio
        || requested(options.width, cell_w, viewport_w).is_none()
        || requested(options.height, cell_h, viewport_h).is_none()
    {
        let factor = (f64::from(max_w) / w).min(f64::from(max_h) / h).min(1.0);
        w *= factor;
        h *= factor;
    } else {
        w = w.min(f64::from(max_w));
        h = h.min(f64::from(max_h));
    }
    let mut width = (w.round() as u32).clamp(1, max_w);
    let mut height = (h.round() as u32).clamp(1, max_h);
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        let factor = ((MAX_PIXELS as f64) / (f64::from(width) * f64::from(height))).sqrt();
        width = (f64::from(width) * factor).floor().max(1.0) as u32;
        height = (f64::from(height) * factor).floor().max(1.0) as u32;
    }
    let rgba = if (width, height) == (source_w, source_h) {
        rgba
    } else {
        let input = image::RgbaImage::from_raw(source_w, source_h, rgba)?;
        image::imageops::resize(&input, width, height, image::imageops::FilterType::Triangle)
            .into_raw()
    };
    let rows = height.div_ceil(cell_h).min(u32::from(size.rows)).max(1) as u16;
    Some(PreparedImage {
        width,
        height,
        rgba,
        rows,
    })
}
