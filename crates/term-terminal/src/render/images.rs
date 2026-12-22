//! Image anchor placement and painting.
//!
//! Kitty, sixel and iTerm images reach the renderer through
//! [`term_vt::media::VtImage`] and `TerminalView`'s `image_cache`. This
//! module turns an image's anchor into a viewport rectangle and paints the
//! textures the cache already uploaded.

use std::sync::Arc;

use gpui::{Bounds, Corners, Pixels, RenderImage, Window, point, px, size};
use term_vt::media::{VtImage, VtImageLayer};

use super::element::CellGeom;

/// One painted image layer: `(layer, destination cell region, source texture
/// region, texture)`. The source region lets a placement crop a shared
/// texture, as Unicode placeholders do.
pub type ImagePlacement = (
    VtImageLayer,
    Bounds<Pixels>,
    Bounds<Pixels>,
    Arc<RenderImage>,
);

/// Width in texels of the replicated edge border added around uploaded image
/// textures. The GPUI atlas samples with linear filtering; this ring keeps
/// filtering at the image's outer edge on a copy of its own edge texels instead
/// of the atlas gutter.
pub const ATLAS_PADDING_RING: usize = 3;

/// Pad a BGRA8 image with a replicated `ring`-texel border and bleed opaque
/// colour into transparent pixels that touch opaque ones.
///
/// GPUI's atlas samples with linear filtering on straight-alpha textures.
/// Where an opaque texel neighbours a transparent one (chafa, for example,
/// pads its Kitty output with transparent rows and columns), bilinear
/// interpolation mixes the opaque colour with the transparent texel's RGB
/// (usually zero), which darkens the boundary into a visible one-pixel line.
/// Copying the nearest opaque colour into those transparent pixels' RGB while
/// keeping their alpha at zero makes the interpolated colour stay at the
/// image's edge colour as alpha fades out.
#[must_use]
pub fn pad_bgra_for_atlas(
    width: u32,
    height: u32,
    bgra: &[u8],
    ring: usize,
) -> Option<(u32, u32, Vec<u8>)> {
    let width_usize = usize::try_from(width).ok()?;
    let height_usize = usize::try_from(height).ok()?;
    if width_usize == 0 || height_usize == 0 {
        return None;
    }
    let source_row = width_usize.checked_mul(4)?;
    if bgra.len() < source_row.checked_mul(height_usize)? {
        return None;
    }
    let padded_w = width_usize.checked_add(ring.checked_mul(2)?)?;
    let padded_h = height_usize.checked_add(ring.checked_mul(2)?)?;
    let padded_row = padded_w.checked_mul(4)?;
    let mut padded = vec![0u8; padded_row.checked_mul(padded_h)?];

    // Interior: copy every texel, bleeding an opaque neighbour's colour into
    // the RGB of transparent texels (alpha stays 0).
    for y in 0..height_usize {
        for x in 0..width_usize {
            let s = (y * width_usize + x) * 4;
            let mut px = [bgra[s], bgra[s + 1], bgra[s + 2], bgra[s + 3]];
            if px[3] == 0 {
                'neighbours: for dy in -1_i32..=1 {
                    for dx in -1_i32..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let (Some(nx), Some(ny)) = (
                            x.checked_add_signed(dx as isize),
                            y.checked_add_signed(dy as isize),
                        ) else {
                            continue;
                        };
                        if nx >= width_usize || ny >= height_usize {
                            continue;
                        }
                        let n = (ny * width_usize + nx) * 4;
                        if bgra[n + 3] != 0 {
                            px[0] = bgra[n];
                            px[1] = bgra[n + 1];
                            px[2] = bgra[n + 2];
                            break 'neighbours;
                        }
                    }
                }
            }
            let d = ((y + ring) * padded_w + (x + ring)) * 4;
            padded[d..d + 4].copy_from_slice(&px);
        }
    }

    // Replicated border from the bled interior.
    for y in 0..padded_h {
        let source_y = y.saturating_sub(ring).min(height_usize - 1) + ring;
        for x in 0..padded_w {
            if (ring..ring + width_usize).contains(&x) && (ring..ring + height_usize).contains(&y) {
                continue;
            }
            let source_x = x.saturating_sub(ring).min(width_usize - 1) + ring;
            let s = (source_y * padded_w + source_x) * 4;
            let px = [padded[s], padded[s + 1], padded[s + 2], padded[s + 3]];
            let d = (y * padded_w + x) * 4;
            padded[d..d + 4].copy_from_slice(&px);
        }
    }

    let padded_w_u32 = u32::try_from(padded_w).ok()?;
    let padded_h_u32 = u32::try_from(padded_h).ok()?;
    Some((padded_w_u32, padded_h_u32, padded))
}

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

/// The viewport rectangle for a placed [`VtImage`], together with the rectangle
/// the whole (padded) texture would occupy.
///
/// Image textures are padded with a replicated edge border `ring` texels
/// wide on every side, so the image interior is `texture_size - 2 * ring`.
/// For a full-image placement the second rectangle is `destination` expanded
/// by that border; for a `source_*` crop it is positioned so the crop's slice
/// of the texture lands on `destination`.
///
/// `destination` is snapped outward to whole device pixels first (see
/// [`snap_bounds_outward`]), and the padded texture rectangle is derived from
/// that snapped destination, so the image interior maps exactly onto the drawn
/// quad and the replicated border stays outside the sampled source crop.
/// Inputs for [`image_dest_and_source`], grouped so call sites name each value.
#[derive(Clone, Copy)]
pub struct ImagePlacementInput<'a> {
    /// Grid geometry the image is laid out against.
    pub geom: &'a CellGeom,
    /// The image snapshot being placed.
    pub image: &'a VtImage,
    /// Cell width in device-independent pixels, as reported by the snapshot.
    pub cell_width_px: u16,
    /// Cell height in device-independent pixels, as reported by the snapshot.
    pub cell_height_px: u16,
    /// Full width of the padded texture.
    pub texture_w: f32,
    /// Full height of the padded texture.
    pub texture_h: f32,
    /// Replicated edge border width, in texels, on every side of the texture.
    pub ring: f32,
    /// Window scale factor used to snap the destination to device pixels.
    pub scale_factor: f32,
}

#[must_use]
pub fn image_dest_and_source(
    input: ImagePlacementInput<'_>,
) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
    let ImagePlacementInput {
        geom,
        image,
        cell_width_px,
        cell_height_px,
        texture_w,
        texture_h,
        ring,
        scale_factor,
    } = input;
    let dest = snap_bounds_outward(
        image_bounds(geom, image, cell_width_px, cell_height_px)?,
        scale_factor,
    );
    let inner_w = texture_w - 2.0 * ring;
    let inner_h = texture_h - 2.0 * ring;
    if inner_w <= 0.0 || inner_h <= 0.0 {
        return Some((dest, dest));
    }
    let sw = image.source_width.max(1) as f32;
    let sh = image.source_height.max(1) as f32;
    let sx = image.source_x as f32;
    let sy = image.source_y as f32;
    let whole = Bounds::new(
        point(
            dest.origin.x - dest.size.width * ((ring + sx) / sw),
            dest.origin.y - dest.size.height * ((ring + sy) / sh),
        ),
        size(
            dest.size.width * (texture_w / sw),
            dest.size.height * (texture_h / sh),
        ),
    );
    Some((dest, whole))
}

/// Snap a destination rect outward to whole device pixels.
///
/// The quad must cover every pixel the image occupies: rounding the far edges
/// down can leave up to one device pixel of cell background along the right
/// and bottom — a thin line beside the image. Floor the near edges and ceil
/// the far edges so the drawn rectangle always covers the destination; the
/// up-to-one-pixel overshoot lands on neighbouring background and is invisible.
fn snap_bounds_outward(bounds: Bounds<Pixels>, scale_factor: f32) -> Bounds<Pixels> {
    let scale = if scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let left = (bounds.origin.x.as_f32() * scale).floor() / scale;
    let top = (bounds.origin.y.as_f32() * scale).floor() / scale;
    let right = ((bounds.origin.x.as_f32() + bounds.size.width.as_f32()) * scale).ceil() / scale;
    let bottom = ((bounds.origin.y.as_f32() + bounds.size.height.as_f32()) * scale).ceil() / scale;
    Bounds::new(
        point(px(left), px(top)),
        size(px(right - left), px(bottom - top)),
    )
}

/// Paint the `layer`'s `(layer, destination, texture_rect, texture)` placements,
/// clipping each to the grid viewport.
///
/// Images are grouped by their engine layer so the caller can paint
/// below-background, below-text and above-text images at the same points in the
/// cell pass as the legacy canvas. `texture_rect` is the rectangle the whole
/// texture maps to, so a placement that crops a `source_*` region (Unicode
/// placeholders) samples only that slice.
pub fn paint_images(
    window: &mut Window,
    geom: &CellGeom,
    layer: VtImageLayer,
    images: &[ImagePlacement],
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
    for (image_layer, destination, texture_rect, texture) in images {
        if *image_layer != layer {
            continue;
        }
        let clipped = destination.intersect(&viewport);
        if clipped.size.width <= Pixels::ZERO || clipped.size.height <= Pixels::ZERO {
            continue;
        }
        let _ = window.paint_image(
            clipped,
            *texture_rect,
            Corners::default(),
            texture.clone(),
            0,
            false,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{point, px, size};
    use term_vt::media::{VtImage, VtImageLayer, VtImagePixels};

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
    fn snap_bounds_outward_covers_the_destination() {
        // At 2x, fractional edges round outward so the quad covers every
        // device pixel the image touches; a half-pixel shortfall at the far
        // edges would show as a one-pixel background line along the right and
        // bottom of the image.
        let dest = Bounds::new(point(px(16.25), px(54.25)), size(px(16.0), px(36.5)));
        let got = snap_bounds_outward(dest, 2.0);
        assert_eq!(got.origin, point(px(16.0), px(54.0)));
        assert_eq!(got.size, size(px(16.5), px(37.0)));
        assert!(got.origin.x <= dest.origin.x);
        assert!(got.origin.y <= dest.origin.y);
        assert!(got.origin.x + got.size.width >= dest.origin.x + dest.size.width);
        assert!(got.origin.y + got.size.height >= dest.origin.y + dest.size.height);

        // Aligned rectangles pass through unchanged.
        let flat = Bounds::new(point(px(8.0), px(18.0)), size(px(16.0), px(36.0)));
        assert_eq!(snap_bounds_outward(flat, 2.0), flat);
    }

    #[test]
    fn image_dest_and_source_maps_full_and_cropped_textures() {
        let g = geom(0.0, 0.0);
        // 16x32 image padded to an 18x34 texture; cell grid is 8x18 painted.
        let full = image(2, 3);
        let (dest, whole) = image_dest_and_source(ImagePlacementInput {
            geom: &g,
            image: &full,
            cell_width_px: 8,
            cell_height_px: 16,
            texture_w: 18.0,
            texture_h: 34.0,
            ring: 1.0,
            scale_factor: 1.0,
        })
        .expect("visible");
        assert_eq!(dest.origin, point(px(16.0), px(54.0)));
        assert_eq!(dest.size, size(px(16.0), px(36.0)));
        // The whole texture expands by the one-pixel border on each side.
        assert_eq!(whole.origin, point(px(15.0), px(54.0 - 36.0 / 32.0)));
        assert_eq!(whole.size, size(px(18.0), px(36.0 * 34.0 / 32.0)));

        // Cropping the left half keeps the same destination but shifts the
        // texture mapping so only that slice is sampled.
        let mut left = full.clone();
        left.source_width = 8;
        let (left_dest, left_whole) = image_dest_and_source(ImagePlacementInput {
            geom: &g,
            image: &left,
            cell_width_px: 8,
            cell_height_px: 16,
            texture_w: 18.0,
            texture_h: 34.0,
            ring: 1.0,
            scale_factor: 1.0,
        })
        .expect("visible");
        assert_eq!(left_dest, dest);
        assert_eq!(left_whole.origin.x, px(16.0 - 16.0 / 8.0));
        assert_eq!(left_whole.size.width, px(16.0 * 18.0 / 8.0));
    }

    #[test]
    fn image_dest_and_source_snaps_destination_before_mapping_padding() {
        // Fractional cells (Ubuntu Mono at 13px is ~7.8 x 17.1) place the
        // image on non-device-pixel edges. The destination snaps outward, and
        // the padded texture rectangle must be derived from the snapped rect
        // so the interior maps exactly onto it and the replicated border stays
        // outside the sampled source crop.
        let g = CellGeom {
            origin: point(px(0.4), px(0.3)),
            cell_width: px(7.83),
            line_height: px(17.3),
            cols: 80,
            rows: 24,
        };
        let full = image(2, 3);
        for scale in [1.0_f32, 2.0] {
            let (dest, whole) = image_dest_and_source(ImagePlacementInput {
                geom: &g,
                image: &full,
                cell_width_px: 8,
                cell_height_px: 16,
                texture_w: 18.0,
                texture_h: 34.0,
                ring: 1.0,
                scale_factor: scale,
            })
            .expect("visible");
            // Destination edges lie on device pixels.
            for edge in [
                dest.origin.x.as_f32(),
                dest.origin.y.as_f32(),
                dest.origin.x.as_f32() + dest.size.width.as_f32(),
                dest.origin.y.as_f32() + dest.size.height.as_f32(),
            ] {
                assert!(
                    ((edge * scale).round() - edge * scale).abs() < 1e-3,
                    "edge {edge} not snapped at scale {scale}"
                );
            }
            // The 1-texel ring maps outside the snapped destination on every
            // side, so a source crop of the interior samples no ring texels.
            let ring_x = dest.size.width.as_f32() * (1.0 / 16.0);
            let ring_y = dest.size.height.as_f32() * (1.0 / 32.0);
            assert!((dest.origin.x.as_f32() - (whole.origin.x.as_f32() + ring_x)).abs() < 1e-3);
            assert!((dest.origin.y.as_f32() - (whole.origin.y.as_f32() + ring_y)).abs() < 1e-3);
            let inner_right = whole.origin.x.as_f32() + whole.size.width.as_f32() * (17.0 / 18.0);
            let inner_bottom = whole.origin.y.as_f32() + whole.size.height.as_f32() * (33.0 / 34.0);
            assert!(
                (inner_right - (dest.origin.x.as_f32() + dest.size.width.as_f32())).abs() < 1e-3
            );
            assert!(
                (inner_bottom - (dest.origin.y.as_f32() + dest.size.height.as_f32())).abs() < 1e-3
            );
        }
    }

    #[test]
    fn pad_bgra_for_atlas_replicates_border_and_bleeds_opaque_colour() {
        // 2x1: opaque edge pixel beside a fully transparent pixel (as chafa
        // emits for its padding). ring = 1.
        let opaque = [30, 20, 10, 255]; // BGRA
        let transparent = [0, 0, 0, 0];
        let src = [opaque, transparent].concat();
        let (w, h, padded) = pad_bgra_for_atlas(2, 1, &src, 1).expect("padded");
        assert_eq!((w, h), (4, 3));
        let px = |x: usize, y: usize| -> [u8; 4] {
            let i = (y * w as usize + x) * 4;
            padded[i..i + 4].try_into().unwrap()
        };
        // Interior opaque pixel and its replicated border keep their colour.
        for (x, y) in [(1, 1), (0, 1), (1, 0), (1, 2)] {
            assert_eq!(px(x, y), opaque, "opaque at ({x},{y})");
        }
        // The transparent pixel next to an opaque one keeps alpha 0 but takes
        // the opaque colour so linear filtering cannot darken the boundary.
        for (x, y) in [(2, 1), (3, 1), (2, 0), (2, 2)] {
            assert_eq!(px(x, y), [30, 20, 10, 0], "bleed at ({x},{y})");
        }
        // An all-transparent image has nothing to bleed.
        let (w, h, padded) = pad_bgra_for_atlas(1, 1, &transparent, 1).expect("padded");
        assert_eq!((w, h), (3, 3));
        assert!(padded.as_chunks::<4>().0.iter().all(|p| *p == transparent));
        // Degenerate inputs are rejected rather than panicking.
        assert!(pad_bgra_for_atlas(0, 1, &[], 1).is_none());
        assert!(pad_bgra_for_atlas(2, 1, &src[..4], 1).is_none());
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
