//! Image anchor placement and painting.
//!
//! Kitty, sixel and iTerm images reach the renderer through
//! [`metroterm_vt::media::VtImage`] and `TerminalView`'s `image_cache`. This
//! module turns an image's anchor into a viewport rectangle and paints the
//! textures the cache already uploaded.

use std::sync::Arc;

use gpui::{Bounds, Corners, Pixels, RenderImage, Window, point, px, size};
use metroterm_vt::media::{VtImage, VtImageLayer};

use super::element::CellGeom;

/// The viewport rectangle for an image anchored at `anchor_row`.
///
/// `anchor_row` is the image's line counted from the top of scrollback, so the
/// visible row is `anchor_row - history_size + display_offset`. Images whose
/// anchor row falls outside the viewport are skipped; an image anchored inside
/// the viewport may still extend past its bottom edge and is clipped when
/// painted. `image_w`/`image_h` are the destination size in logical pixels.
#[must_use]
pub fn image_rect(
    geom: &CellGeom,
    anchor_row: i32,
    display_offset: i32,
    history_size: usize,
    image_w: u32,
    image_h: u32,
) -> Option<Bounds<Pixels>> {
    if image_w == 0 || image_h == 0 {
        return None;
    }
    let history_size = i32::try_from(history_size).ok()?;
    let screen_row = anchor_row
        .saturating_sub(history_size)
        .saturating_add(display_offset);
    if screen_row < 0 || screen_row as usize >= geom.rows {
        return None;
    }
    let origin = point(
        geom.origin.x,
        geom.origin.y + geom.line_height * (screen_row as f32),
    );
    Some(Bounds::new(
        origin,
        size(px(image_w as f32), px(image_h as f32)),
    ))
}

/// The viewport rectangle for a placed [`VtImage`].
///
/// `VtImage::viewport_row`/`viewport_col` are already in viewport cells (the
/// engine adds `display_offset` when it builds the frame), so they map straight
/// onto [`CellGeom`]. `cell_width_px`/`cell_height_px` are the terminal's own
/// cell size in device pixels; scaling by the ratio between those and the
/// painted cell size keeps the image aligned when the two differ.
#[must_use]
pub fn image_bounds(
    geom: &CellGeom,
    image: &VtImage,
    cell_width_px: u16,
    cell_height_px: u16,
) -> Option<Bounds<Pixels>> {
    if image.pixel_width == 0 || image.pixel_height == 0 {
        return None;
    }
    let ratio_x = geom.cell_width.as_f32() / f32::from(cell_width_px.max(1));
    let ratio_y = geom.line_height.as_f32() / f32::from(cell_height_px.max(1));
    let x = geom.origin.x
        + geom.cell_width * (image.viewport_col as f32)
        + px(image.cell_offset_x as f32 * ratio_x);
    let y = geom.origin.y
        + geom.line_height * (image.viewport_row as f32)
        + px(image.cell_offset_y as f32 * ratio_y);
    Some(Bounds::new(
        point(x, y),
        size(
            px(image.pixel_width as f32 * ratio_x),
            px(image.pixel_height as f32 * ratio_y),
        ),
    ))
}

/// Paint the `layer`'s `(layer, destination, texture)` placements, clipping
/// each to the grid viewport.
///
/// Images are grouped by their engine layer so the caller can paint
/// below-background, below-text and above-text images at the same points in the
/// cell pass as the legacy canvas.
///
/// `TerminalView` uploads images with a one-pixel replicated border so the
/// atlas' linear filtering does not bleed transparent neighbours into the
/// image. The border is mapped outside `destination` here, so only the image's
/// interior is visible.
pub fn paint_images(
    window: &mut Window,
    geom: &CellGeom,
    layer: VtImageLayer,
    images: &[(VtImageLayer, Bounds<Pixels>, Arc<RenderImage>)],
) {
    if images.is_empty() {
        return;
    }
    let viewport = Bounds::new(
        geom.origin,
        size(
            geom.cell_width * (geom.cols as f32),
            geom.line_height * (geom.rows as f32),
        ),
    );
    for (image_layer, destination, texture) in images {
        if *image_layer != layer {
            continue;
        }
        let clipped = destination.intersect(&viewport);
        if clipped.size.width <= Pixels::ZERO || clipped.size.height <= Pixels::ZERO {
            continue;
        }
        let whole = padded_whole(*destination, texture);
        let _ = window.paint_image(
            clipped,
            whole,
            Corners::default(),
            texture.clone(),
            0,
            false,
        );
    }
}

/// Expand `destination` by the one-pixel replicated border on each edge.
///
/// Textures in `TerminalView`'s image cache are always padded by one pixel, so
/// the source interior is `texture_size - 2`. Degenerate textures that cannot
/// hold a border map one-to-one onto `destination`.
fn padded_whole(destination: Bounds<Pixels>, texture: &RenderImage) -> Bounds<Pixels> {
    let texture_size = texture.size(0);
    let texture_w = texture_size.width.0 as f32;
    let texture_h = texture_size.height.0 as f32;
    let inner_w = texture_w - 2.0;
    let inner_h = texture_h - 2.0;
    if inner_w <= 0.0 || inner_h <= 0.0 {
        return destination;
    }
    let pad_x = destination.size.width / inner_w;
    let pad_y = destination.size.height / inner_h;
    Bounds::new(
        point(destination.origin.x - pad_x, destination.origin.y - pad_y),
        size(
            destination.size.width * (texture_w / inner_w),
            destination.size.height * (texture_h / inner_h),
        ),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{point, px, size};
    use metroterm_vt::media::{VtImage, VtImageLayer, VtImagePixels};

    use super::*;

    fn geom(origin_x: f32, origin_y: f32) -> CellGeom {
        CellGeom {
            origin: point(px(origin_x), px(origin_y)),
            cell_width: px(8.0),
            line_height: px(18.0),
            cols: 80,
            rows: 24,
        }
    }

    fn image(viewport_col: i32, viewport_row: i32) -> VtImage {
        VtImage {
            pixels: Arc::new(VtImagePixels {
                generation: 1,
                width: 16,
                height: 32,
                bgra: Box::new([]),
            }),
            layer: VtImageLayer::AboveText,
            viewport_col,
            viewport_row,
            cell_offset_x: 0,
            cell_offset_y: 0,
            pixel_width: 16,
            pixel_height: 32,
            source_x: 0,
            source_y: 0,
            source_width: 16,
            source_height: 32,
        }
    }

    #[test]
    fn image_rect_places_anchor_in_viewport() {
        let g = geom(10.0, 20.0);
        // 100 history rows, anchor 103 -> screen row 3.
        let rect = image_rect(&g, 103, 0, 100, 64, 48).expect("row is visible");
        assert_eq!(rect.origin, point(px(10.0), px(20.0 + 3.0 * 18.0)));
        assert_eq!(rect.size, size(px(64.0), px(48.0)));
    }

    #[test]
    fn image_rect_rejects_rows_outside_the_viewport() {
        let g = geom(0.0, 0.0);
        assert!(
            image_rect(&g, 99, 0, 100, 64, 48).is_none(),
            "one row above the viewport"
        );
        assert!(
            image_rect(&g, 124, 0, 100, 64, 48).is_none(),
            "one row below the viewport"
        );
        assert!(
            image_rect(&g, 0, 0, 0, 0, 48).is_none(),
            "zero-width images are not painted"
        );
        assert!(
            image_rect(&g, 0, 0, 0, 64, 0).is_none(),
            "zero-height images are not painted"
        );
    }

    #[test]
    fn image_rect_follows_scrolling() {
        let g = geom(0.0, 0.0);
        let y = |offset: i32| {
            image_rect(&g, 105, offset, 100, 8, 18)
                .expect("visible")
                .origin
                .y
        };
        assert_eq!(y(0), px(5.0 * 18.0));
        assert_eq!(y(2), px(7.0 * 18.0));
        assert_eq!(y(18), px(23.0 * 18.0));
        assert!(
            image_rect(&g, 105, 19, 100, 8, 18).is_none(),
            "scrolling one more row pushes the anchor below the viewport"
        );
    }

    #[test]
    fn image_bounds_scales_to_the_current_cell_geometry() {
        let g = geom(0.0, 0.0);
        // The terminal's own cells are 8x16 px; the view paints 8x18 px, so
        // the image stretches vertically by 18/16.
        let rect = image_bounds(&g, &image(2, 3), 8, 16).expect("visible");
        assert_eq!(rect.origin, point(px(16.0), px(54.0)));
        assert_eq!(rect.size, size(px(16.0), px(36.0)));
    }

    #[test]
    fn image_bounds_applies_cell_offsets() {
        let g = geom(0.0, 0.0);
        let mut image = image(1, 1);
        image.cell_offset_x = 8;
        image.cell_offset_y = 16;
        let rect = image_bounds(&g, &image, 8, 16).expect("visible");
        assert_eq!(rect.origin, point(px(8.0 + 8.0), px(18.0 + 18.0)));
    }
}
