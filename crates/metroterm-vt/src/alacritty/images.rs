//! Bounded static SIXEL, iTerm and Kitty images anchored to Alacritty rows.
mod kitty_delete;

use super::AlacrittyCore;
use crate::{
    TerminalGridSize,
    media::{ImageProtocol, PreparedImage, VtImage, VtImageLayer, VtImagePixels},
};
use alacritty_terminal::{
    grid::{Dimensions, Grid},
    index::Line,
    term::cell::Cell,
    vte::ansi::Handler,
};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

const MAX_PLACEMENTS: usize = 128;
const MAX_STORED_BYTES: usize = 64 * 1024 * 1024;

/// Decode one kitty graphics payload (24/32-bit raw or PNG) shared by
/// transmits and animation frame uploads. Returns RGBA bytes.
fn decode_kitty_frame(
    header: &crate::media::KittyHeader,
    frames: &[Vec<u8>],
) -> Result<(u32, u32, Vec<u8>), &'static str> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::io::Read;

    let format = match header.get(b'f').unwrap_or("32") {
        "24" => 24,
        "32" => 32,
        "100" => 100,
        _ => return Err("EINVAL:unsupported pixel format"),
    };
    let mut encoded = Vec::new();
    for frame in frames {
        let Some(h) = crate::media::KittyHeader::parse(frame) else {
            return Err("EINVAL:invalid chunk");
        };
        let Ok(bytes) = STANDARD.decode(h.payload) else {
            return Err("EINVAL:invalid base64");
        };
        if encoded.len().saturating_add(bytes.len()) > crate::media::MAX_ENCODED_BYTES {
            return Err("E2BIG:image payload exceeds limit");
        }
        encoded.extend(bytes);
    }
    let decoded = if header.get(b'o') == Some("z") {
        let mut bytes = Vec::new();
        let cap = crate::media::MAX_PIXELS * 4;
        let mut decoder = flate2::read::ZlibDecoder::new(encoded.as_slice()).take(cap + 1);
        if decoder.read_to_end(&mut bytes).is_err() || bytes.len() as u64 > cap {
            return Err("E2BIG:invalid or oversized compressed image");
        }
        bytes
    } else {
        encoded
    };
    if format == 100 {
        let payload = STANDARD.encode(&decoded);
        let wire = format!("File=inline=1:{payload}");
        let Ok(image) = crate::media::decode_inline(wire.as_bytes()) else {
            return Err("EINVAL:invalid PNG image");
        };
        // Only PNG is specified by f=100; verify the signature before using
        // the generic bounded inline decoder.
        if !decoded.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err("EINVAL:expected PNG");
        }
        if header.number(b's').is_some_and(|w| w != image.width)
            || header.number(b'v').is_some_and(|h| h != image.height)
        {
            return Err("EINVAL:image size mismatch");
        }
        return Ok((image.width, image.height, image.rgba));
    }
    let (Some(width), Some(height)) = (header.number(b's'), header.number(b'v')) else {
        return Err("EINVAL:missing image dimensions");
    };
    let pixels = u64::from(width) * u64::from(height);
    if width == 0
        || height == 0
        || width > crate::media::MAX_DIMENSION
        || height > crate::media::MAX_DIMENSION
        || pixels > crate::media::MAX_PIXELS
    {
        return Err("E2BIG:image dimensions exceed limit");
    }
    let channels = if format == 24 { 3 } else { 4 };
    if decoded.len() != pixels as usize * channels {
        return Err("EINVAL:image payload size mismatch");
    }
    let rgba = if channels == 4 {
        decoded
    } else {
        let mut out = Vec::with_capacity(pixels as usize * 4);
        for pixel in decoded.as_chunks::<3>().0 {
            out.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
        }
        out
    };
    Ok((width, height, rgba))
}
static NEXT_IMAGE_GENERATION: AtomicU64 = AtomicU64::new(1);
static NEXT_PLACEMENT: AtomicU64 = AtomicU64::new(1);

struct Placement {
    token: u64,
    parent: Option<u64>,
    delta_x: i32,
    delta_y: i32,
    anchor: u64,
    column: u16,
    image: Arc<VtImagePixels>,
    kitty: bool,
    kitty_id: Option<u32>,
    z_index: i32,
    placement_id: Option<u32>,
    layer: VtImageLayer,
    pixel_width: u32,
    pixel_height: u32,
}

/// One playback frame: the root frame mirrors the stored asset while later
/// entries arrive through `a=f`. `gap_ms` is the delay before showing the
/// *next* frame (root defaults to 0, other frames to 40ms).
struct AnimFrame {
    pixels: Arc<VtImagePixels>,
    gap_ms: u64,
}

/// Per-image kitty animation state (`a=f` uploads + `a=a` playback).
struct KittyAnimation {
    frames: Vec<AnimFrame>,
    current: usize,
    /// 0 = stopped, 2 = loading (hold at last frame), 3 = running (looping).
    mode: u8,
    /// `None` = loop forever (v=1); `Some(n)` = n further wraps left.
    loops_left: Option<u64>,
    started_at: Option<u64>,
    next_at: u64,
}

#[derive(Default)]
pub(super) struct ImageStore {
    placements: Vec<Placement>,
    bytes: usize,
    kitty_assets: HashMap<u32, Arc<VtImagePixels>>,
    kitty_asset_bytes: usize,
    kitty_animations: HashMap<u32, KittyAnimation>,
}

impl ImageStore {
    fn collect(&mut self, primary: &Grid<Cell>, alternate: &Grid<Cell>) {
        if self.placements.is_empty() {
            return;
        }
        let mut anchors = HashSet::new();
        for grid in [primary, alternate] {
            for line in -(grid.history_size() as i32)..grid.screen_lines() as i32 {
                if let Some(anchor) = grid[Line(line)].image_anchor() {
                    anchors.insert(anchor);
                }
            }
        }
        self.placements
            .retain(|p| p.parent.is_some() || anchors.contains(&p.anchor));
        self.prune_orphans();
        self.bytes = self.placements.iter().map(|p| p.image.bgra.len()).sum();
    }

    fn has_room(&self, extra: usize) -> bool {
        self.placements.len() < MAX_PLACEMENTS
            && self
                .bytes
                .saturating_add(self.kitty_asset_bytes)
                .saturating_add(extra)
                <= MAX_STORED_BYTES
    }

    /// Follow wrapped fragments created by primary-screen width shrink. A row
    /// identity alone cannot represent a column moving into a continuation.
    pub(super) fn remap_narrowed_primary(&mut self, grid: &mut Grid<Cell>, columns: u16) {
        use alacritty_terminal::{
            index::{Column, Point},
            term::cell::Flags,
        };
        let wanted: HashSet<_> = self
            .placements
            .iter()
            .filter(|p| p.column >= columns)
            .map(|p| p.anchor)
            .collect();
        if wanted.is_empty() {
            return;
        }
        let mut positions = HashMap::new();
        for line in -(grid.history_size() as i32)..grid.screen_lines() as i32 {
            if let Some(id) = grid[Line(line)]
                .image_anchor()
                .filter(|id| wanted.contains(id))
            {
                positions.insert(id, line);
            }
        }
        let mut moves = Vec::new();
        for (idx, p) in self
            .placements
            .iter()
            .enumerate()
            .filter(|(_, p)| p.column >= columns)
        {
            let Some(mut line) = positions.get(&p.anchor).copied() else {
                continue;
            };
            let mut remaining = usize::from(p.column) / usize::from(columns);
            while remaining > 0
                && line + 1 < grid.screen_lines() as i32
                && grid[Point::new(Line(line), Column(usize::from(columns) - 1))]
                    .flags
                    .contains(Flags::WRAPLINE)
            {
                line += 1;
                remaining -= 1;
            }
            if Some(&line) != positions.get(&p.anchor) {
                moves.push((idx, line));
            }
        }
        for (idx, line) in moves {
            self.placements[idx].anchor = grid[Line(line)].ensure_image_anchor();
        }
    }

    pub(super) fn clamp_columns(&mut self, columns: u16) {
        for placement in &mut self.placements {
            placement.column = placement.column.min(columns - 1);
        }
    }

    fn prune_orphans(&mut self) {
        loop {
            let tokens: HashSet<_> = self.placements.iter().map(|p| p.token).collect();
            let old_len = self.placements.len();
            self.placements
                .retain(|p| p.parent.is_none_or(|parent| tokens.contains(&parent)));
            if self.placements.len() == old_len {
                break;
            }
        }
    }

    fn remove_kitty(&mut self, id: u32, placement: Option<u32>, delete_asset: bool) {
        let mut previously_placed: HashSet<_> =
            self.placements.iter().filter_map(|p| p.kitty_id).collect();
        previously_placed.insert(id);
        self.placements.retain(|p| {
            p.kitty_id != Some(id) || placement.is_some_and(|pid| p.placement_id != Some(pid))
        });
        self.prune_orphans();
        self.bytes = self.placements.iter().map(|p| p.image.bgra.len()).sum();
        if delete_asset {
            let remaining: HashSet<_> = self.placements.iter().filter_map(|p| p.kitty_id).collect();
            for id in previously_placed.difference(&remaining) {
                if let Some(anim) = self.kitty_animations.remove(id) {
                    // The stored asset is frames[0]; every frame byte was
                    // counted once, so release the whole animation in one pass.
                    let total: usize = anim.frames.iter().map(|f| f.pixels.bgra.len()).sum();
                    self.kitty_asset_bytes = self.kitty_asset_bytes.saturating_sub(total);
                    self.kitty_assets.remove(id);
                } else if let Some(asset) = self.kitty_assets.remove(id) {
                    self.kitty_asset_bytes =
                        self.kitty_asset_bytes.saturating_sub(asset.bgra.len());
                }
            }
        }
    }

    /// Append (or edit) an `a=f` frame without touching the displayed
    /// asset; playback starts only through `kitty_animate`.
    pub(super) fn kitty_push_frame(
        &mut self,
        id: u32,
        image: Arc<VtImagePixels>,
        frame_no: Option<u32>,
        gap_ms: u64,
    ) -> Result<(), &'static str> {
        let Some(asset) = self.kitty_assets.get(&id).cloned() else {
            return Err("ENOENT:image not found");
        };
        if self.kitty_asset_bytes.saturating_add(image.bgra.len()) > MAX_STORED_BYTES {
            return Err("E2BIG:graphics storage limit");
        }
        let pushed = {
            let anim = self
                .kitty_animations
                .entry(id)
                .or_insert_with(|| KittyAnimation {
                    frames: vec![AnimFrame {
                        pixels: asset,
                        gap_ms: 0,
                    }],
                    current: 0,
                    mode: 0,
                    loops_left: None,
                    started_at: None,
                    next_at: 0,
                });
            match frame_no.map(|n| n as usize) {
                Some(index) if index >= 1 && index <= anim.frames.len() => {
                    anim.frames[index - 1].pixels = image;
                    anim.frames[index - 1].gap_ms = gap_ms;
                }
                Some(_) => return Err("EINVAL:invalid frame number"),
                None => anim.frames.push(AnimFrame {
                    pixels: image,
                    gap_ms,
                }),
            }
            anim.frames.last().map_or(0, |f| f.pixels.bgra.len())
        };
        // Edit-in-place keeps the byte total unchanged; only appends grow it.
        if frame_no.is_none() {
            self.kitty_asset_bytes += pushed;
        }
        Ok(())
    }

    /// Animation control (`a=a`): per-frame gap via `r`/`z`, run state via
    /// `s`, loop count via `v`.
    pub(super) fn kitty_animate(
        &mut self,
        id: u32,
        frame_no: Option<u32>,
        gap: Option<i64>,
        state: Option<u32>,
        loops: Option<u32>,
    ) -> Result<(), &'static str> {
        let Some(asset) = self.kitty_assets.get(&id).cloned() else {
            return Err("ENOENT:image not found");
        };
        let anim = self
            .kitty_animations
            .entry(id)
            .or_insert_with(|| KittyAnimation {
                frames: vec![AnimFrame {
                    pixels: asset,
                    gap_ms: 0,
                }],
                current: 0,
                mode: 0,
                loops_left: None,
                started_at: None,
                next_at: 0,
            });
        if let (Some(index), Some(gap)) = (frame_no, gap) {
            let index = index as usize;
            if index < 1 || index > anim.frames.len() {
                return Err("EINVAL:invalid frame number");
            }
            // z=0 keeps the previous gap; negative gaps are gapless.
            let gap = if gap == 0 {
                anim.frames[index - 1].gap_ms
            } else if gap < 0 {
                0
            } else {
                gap as u64
            };
            anim.frames[index - 1].gap_ms = gap;
        }
        if let Some(state) = state {
            match state {
                1 => {
                    anim.mode = 0;
                    anim.loops_left = None;
                    anim.started_at = None;
                }
                2 | 3 => {
                    anim.mode = state as u8;
                    anim.started_at = None;
                    if let Some(v) = loops {
                        anim.loops_left = match v {
                            0 | 1 => None,
                            n => Some(u64::from(n) - 1),
                        };
                    }
                }
                _ => return Err("EINVAL:invalid animation state"),
            }
        }
        Ok(())
    }

    /// Advance due animations to the next frame; returns true when the
    /// displayed pixels changed and a repaint is required.
    pub(super) fn tick_animations(&mut self, now_ms: u64) -> bool {
        let ids: Vec<u32> = self.kitty_animations.keys().copied().collect();
        let mut changed = false;
        for id in ids {
            let Some(anim) = self.kitty_animations.get_mut(&id) else {
                continue;
            };
            if anim.mode < 2 || anim.frames.len() < 2 {
                continue;
            }
            if anim.started_at.is_none() {
                // Playback is timed from the first tick after `a=a` so feeds
                // and wall-clock time never share an epoch. The root frame's
                // gap applies from this baseline.
                anim.started_at = Some(now_ms);
                anim.next_at = now_ms.saturating_add(anim.frames[anim.current].gap_ms);
                continue;
            }
            if now_ms < anim.next_at {
                continue;
            }
            // Step forward; zero-gap frames are drained within this same tick
            // so a gapless root never reaches the screen.
            let mut drained = 0;
            loop {
                if anim.current + 1 < anim.frames.len() {
                    anim.current += 1;
                } else {
                    match anim.mode {
                        2 => break, // loading: hold at the last frame
                        3 => match anim.loops_left {
                            Some(0) => {
                                anim.mode = 0;
                                break;
                            }
                            Some(left) => anim.loops_left = Some(left - 1),
                            None => {}
                        },
                        _ => break,
                    }
                    anim.current = 0;
                }
                drained += 1;
                if anim.frames[anim.current].gap_ms > 0 || drained > anim.frames.len() {
                    break;
                }
            }
            if drained == 0 {
                continue;
            }
            anim.next_at = now_ms.saturating_add(anim.frames[anim.current].gap_ms);
            let frame = anim.frames[anim.current].pixels.clone();
            if let Some(asset) = self.kitty_assets.get_mut(&id) {
                *asset = frame.clone();
            }
            for placement in &mut self.placements {
                if placement.kitty_id == Some(id) {
                    placement.image = frame.clone();
                }
            }
            changed = true;
        }
        changed
    }

    fn positioned(
        &self,
        grid: &Grid<Cell>,
        size: TerminalGridSize,
        offset: i32,
    ) -> Vec<(&Placement, i32, i32)> {
        if self.placements.is_empty() {
            return Vec::new();
        }
        // Compute a conservative viewport band that also covers roots of
        // offscreen relative parents. Ordinary images avoid scanning history.
        let mut relative_rows: HashMap<u64, i32> = HashMap::new();
        let mut min_delta = 0_i32;
        let mut max_bottom = 0_i32;
        for placement in &self.placements {
            let delta = placement
                .parent
                .and_then(|parent| relative_rows.get(&parent).copied())
                .unwrap_or(0)
                .saturating_add(placement.delta_y);
            relative_rows.insert(placement.token, delta);
            let height = placement
                .pixel_height
                .div_ceil(u32::from(size.cell_height_px.max(1))) as i32;
            min_delta = min_delta.min(delta);
            max_bottom = max_bottom.max(delta.saturating_add(height));
        }
        let first = (-offset)
            .saturating_sub(max_bottom)
            .max(-(grid.history_size() as i32));
        let last = i32::from(size.rows)
            .saturating_sub(offset)
            .saturating_sub(min_delta)
            .min(grid.screen_lines() as i32);
        let mut anchors = HashMap::new();
        for line in first..last {
            if let Some(anchor) = grid[Line(line)].image_anchor() {
                anchors.insert(anchor, line + offset);
            }
        }
        let mut positions: HashMap<u64, (i32, i32)> = HashMap::new();
        let mut result = Vec::new();
        // Parents are inserted before children. Replacing a parent first removes
        // its descendants, so this topological ordering stays stable.
        for p in &self.placements {
            let position = match p.parent {
                Some(parent) => positions.get(&parent).and_then(|(x, y)| {
                    Some((x.checked_add(p.delta_x)?, y.checked_add(p.delta_y)?))
                }),
                None => anchors
                    .get(&p.anchor)
                    .map(|row| (i32::from(p.column), *row)),
            };
            let Some((column, row)) = position else {
                continue;
            };
            positions.insert(p.token, (column, row));
            let rows = p
                .pixel_height
                .div_ceil(u32::from(size.cell_height_px.max(1))) as i32;
            let cols = p.pixel_width.div_ceil(u32::from(size.cell_width_px.max(1))) as i32;
            if row >= i32::from(size.rows)
                || row.saturating_add(rows) <= 0
                || column >= i32::from(size.cols)
                || column.saturating_add(cols) <= 0
            {
                continue;
            }
            result.push((p, column, row));
        }
        result
    }
    pub(super) fn visible(&self, grid: &Grid<Cell>, size: TerminalGridSize) -> Vec<VtImage> {
        self.positioned(grid, size, grid.display_offset() as i32)
            .into_iter()
            .map(|(p, column, row)| VtImage {
                pixels: p.image.clone(),
                layer: p.layer,
                viewport_col: column,
                viewport_row: row,
                cell_offset_x: 0,
                cell_offset_y: 0,
                pixel_width: p.pixel_width,
                pixel_height: p.pixel_height,
                source_x: 0,
                source_y: 0,
                source_width: p.image.width,
                source_height: p.image.height,
            })
            .collect()
    }
}

fn kitty_layer(z: i32) -> VtImageLayer {
    if z > 0 {
        VtImageLayer::AboveText
    } else if z < -(1 << 30) {
        VtImageLayer::BelowBackground
    } else {
        VtImageLayer::BelowText
    }
}

impl AlacrittyCore {
    pub(super) fn accept_inline_image(&mut self, protocol: ImageProtocol, data: Vec<u8>) {
        if !matches!(protocol, ImageProtocol::Sixel | ImageProtocol::Iterm) {
            return;
        }
        if !self.images.has_room(0) {
            {
                let term = self.terminal.lock();
                self.images
                    .collect(term.primary_grid(), term.alternate_grid());
            }
        }
        if !self.images.has_room(0) {
            return;
        }
        let display = protocol == ImageProtocol::Sixel && self.graphics_controls.sixel_display_mode;
        let point = self.terminal.lock().grid().cursor.point;
        let column = if display { 0 } else { point.column.0 as u16 };
        let line = if display { Line(0) } else { point.line };
        let Some(PreparedImage {
            width,
            height,
            mut rgba,
            rows,
        }) = crate::media::prepare(
            protocol,
            data,
            &mut self.graphics_controls.sixel,
            self.size,
            column,
        )
        else {
            return;
        };
        if !self.images.has_room(rgba.len()) {
            {
                let term = self.terminal.lock();
                self.images
                    .collect(term.primary_grid(), term.alternate_grid());
            }
        }
        if !self.images.has_room(rgba.len()) {
            return;
        }
        // GPUI expects straight alpha BGRA8.
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let image = Arc::new(VtImagePixels {
            generation: NEXT_IMAGE_GENERATION.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            bgra: rgba.into_boxed_slice(),
        });
        let anchor = self.terminal.lock().grid_mut()[line].ensure_image_anchor();
        self.images.bytes += image.bgra.len();
        self.images.placements.push(Placement {
            token: NEXT_PLACEMENT.fetch_add(1, Ordering::Relaxed),
            parent: None,
            delta_x: 0,
            delta_y: 0,
            anchor,
            column,
            image,
            kitty: false,
            kitty_id: None,
            z_index: 0,
            placement_id: None,
            layer: VtImageLayer::BelowText,
            pixel_width: width,
            pixel_height: height,
        });
        // Do not touch the active or saved cursor in DECSDM display mode.
        if !display {
            for _ in 1..rows {
                self.terminal.lock().linefeed();
            }
        }
    }
}

/// Decode bounded direct RGB/RGBA/PNG transfers. Other Kitty features remain
/// explicit ENOTSUP rather than being silently approximated.
impl AlacrittyCore {
    pub(super) fn accept_kitty(&mut self, frames: &[Vec<u8>]) -> Vec<u8> {
        use crate::media::{KittyHeader, kitty_reply, unsupported};

        let Some(header) = frames.first().and_then(|data| KittyHeader::parse(data)) else {
            return Vec::new();
        };
        let id = header.number(b'i');
        let number = header.number(b'I');
        let quiet = frames
            .iter()
            .filter_map(|f| KittyHeader::parse(f)?.number(b'q'))
            .next_back()
            .unwrap_or(0)
            .min(2) as u8;
        let answer = |message: &str| {
            if message == "OK" && quiet >= 1 {
                Vec::new()
            } else {
                kitty_reply(id, number, quiet, message)
            }
        };
        if (header.get(b'i').is_some() && id.is_none_or(|n| n == 0)) || number.is_some() {
            return answer("EINVAL:invalid image identifier");
        }
        let action = header.get(b'a').unwrap_or("t");
        let placement_id = header.number(b'p');
        if header.get(b'p').is_some() && placement_id.is_none_or(|n| n == 0) {
            return answer("EINVAL:invalid placement identifier");
        }
        if action == "d" {
            return match self.delete_kitty(&header) {
                Ok(()) => answer("OK"),
                Err(message) => answer(message),
            };
        }
        if action == "f" {
            // Animation frame upload: decode like a transmit but keep the
            // displayed asset untouched until `a=a` playback swaps it in.
            let Some(id) = id else {
                return answer("EINVAL:missing image identifier");
            };
            if !self.images.kitty_assets.contains_key(&id) {
                return answer("ENOENT:image not found");
            }
            let (width, height, mut rgba) = match decode_kitty_frame(&header, frames) {
                Ok(decoded) => decoded,
                Err(message) => return answer(message),
            };
            for pixel in rgba.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            let image = Arc::new(VtImagePixels {
                generation: NEXT_IMAGE_GENERATION.fetch_add(1, Ordering::Relaxed),
                width,
                height,
                bgra: rgba.into_boxed_slice(),
            });
            let frame_no = header.number(b'r');
            // z is the new frame's gap: 0/absent = default 40ms, negative = gapless.
            let gap = match header.get(b'z').map(str::parse::<i64>) {
                Some(Ok(z)) if z < 0 => 0,
                Some(Ok(z)) if z > 0 => z as u64,
                Some(Ok(_)) | None => 40,
                Some(Err(_)) => return answer("EINVAL:invalid frame gap"),
            };
            return match self.images.kitty_push_frame(id, image, frame_no, gap) {
                Ok(()) => answer("OK"),
                Err(message) => answer(message),
            };
        }
        if action == "a" {
            let Some(id) = id else {
                return answer("EINVAL:missing image identifier");
            };
            let frame_no = header.number(b'r');
            let gap = header.get(b'z').map(str::parse::<i64>).transpose();
            let Ok(gap) = gap else {
                return answer("EINVAL:invalid frame gap");
            };
            let state = header.number(b's');
            let loops = header.number(b'v');
            return match self.images.kitty_animate(id, frame_no, gap, state, loops) {
                Ok(()) => answer("OK"),
                Err(message) => answer(message),
            };
        }
        if action == "p" {
            if frames.len() != 1
                || header
                    .fields
                    .iter()
                    .enumerate()
                    .any(|(key, v)| v.is_some() && !b"aiqpzCcrPQHV".contains(&(key as u8)))
                || !header.payload.is_empty()
            {
                return unsupported(frames);
            }
            let Some(id) = id else {
                return answer("EINVAL:missing image identifier");
            };
            {
                let term = self.terminal.lock();
                self.images
                    .collect(term.primary_grid(), term.alternate_grid());
            }
            let Some(image) = self.images.kitty_assets.get(&id).cloned() else {
                return answer("ENOENT:image not found");
            };
            let z_index = match header.get(b'z').map(str::parse::<i32>).transpose() {
                Ok(value) => value.unwrap_or(0),
                Err(_) => return answer("EINVAL:invalid layer"),
            };
            let layer = kitty_layer(z_index);
            let preserve_cursor = match header.get(b'C').unwrap_or("0") {
                "0" => false,
                "1" => true,
                _ => return answer("EINVAL:invalid cursor option"),
            };
            let cells = |key, cell_px: u16, natural| -> Option<u32> {
                match header.get(key) {
                    None => Some(natural),
                    Some(value) => value
                        .parse::<u32>()
                        .ok()
                        .filter(|n| *n > 0)
                        .and_then(|n| n.checked_mul(u32::from(cell_px.max(1))))
                        .filter(|n| *n <= crate::media::MAX_DIMENSION),
                }
            };
            let (Some(pixel_width), Some(pixel_height)) = (
                cells(b'c', self.size.cell_width_px, image.width),
                cells(b'r', self.size.cell_height_px, image.height),
            ) else {
                return answer("E2BIG:invalid placement size");
            };
            let relative = header.get(b'P').is_some() || header.get(b'Q').is_some();
            if !relative && (header.get(b'H').is_some() || header.get(b'V').is_some()) {
                return answer("EINVAL:offset requires parent");
            }
            let mut parent = None;
            let mut delta_x = 0;
            let mut delta_y = 0;
            let mut relative_anchor = 0;
            if relative {
                let (Some(parent_id), Some(parent_placement)) =
                    (header.number(b'P'), header.number(b'Q'))
                else {
                    return answer("EINVAL:missing parent identifier");
                };
                let Some(found) = self.images.placements.iter().find(|p| {
                    p.kitty_id == Some(parent_id) && p.placement_id == Some(parent_placement)
                }) else {
                    return answer("ENOPARENT:parent not found");
                };
                if Some(parent_id) == Some(id) && Some(parent_placement) == placement_id {
                    return answer("ECYCLE:placement cycle");
                }
                let mut depth = 1;
                let mut ancestor = found.parent;
                while let Some(token) = ancestor {
                    let Some(p) = self.images.placements.iter().find(|p| p.token == token) else {
                        return answer("ENOPARENT:parent missing");
                    };
                    if p.kitty_id == Some(id)
                        && p.placement_id == placement_id
                        && placement_id.is_some()
                    {
                        return answer("ECYCLE:placement cycle");
                    }
                    depth += 1;
                    if depth > 16 {
                        return answer("ETOODEEP:placement chain too deep");
                    }
                    ancestor = p.parent;
                }
                let parse_offset = |key| -> Option<i32> {
                    header
                        .get(key)
                        .unwrap_or("0")
                        .parse::<i32>()
                        .ok()
                        .filter(|n| n.unsigned_abs() <= 32768)
                };
                let (Some(x), Some(y)) = (parse_offset(b'H'), parse_offset(b'V')) else {
                    return answer("EINVAL:invalid relative offset");
                };
                parent = Some(found.token);
                relative_anchor = found.anchor;
                delta_x = x;
                delta_y = y;
            }
            // Check the complete replacement subtree before mutating state.
            let mut removed: HashSet<u64> = self
                .images
                .placements
                .iter()
                .filter(|p| {
                    p.kitty_id == Some(id)
                        && placement_id.is_some()
                        && p.placement_id == placement_id
                })
                .map(|p| p.token)
                .collect();
            loop {
                let before = removed.len();
                for p in &self.images.placements {
                    if p.parent.is_some_and(|parent| removed.contains(&parent)) {
                        removed.insert(p.token);
                    }
                }
                if removed.len() == before {
                    break;
                }
            }
            let removed_bytes: usize = self
                .images
                .placements
                .iter()
                .filter(|p| removed.contains(&p.token))
                .map(|p| p.image.bgra.len())
                .sum();
            if self.images.placements.len().saturating_sub(removed.len()) >= MAX_PLACEMENTS
                || self
                    .images
                    .bytes
                    .saturating_sub(removed_bytes)
                    .saturating_add(self.images.kitty_asset_bytes)
                    .saturating_add(image.bgra.len())
                    > MAX_STORED_BYTES
            {
                return answer("E2BIG:graphics storage limit");
            }
            if let Some(pid) = placement_id {
                self.images.remove_kitty(id, Some(pid), false);
            }
            let cursor = self.terminal.lock().grid().cursor.point;
            let anchor = if relative {
                relative_anchor
            } else {
                self.terminal.lock().grid_mut()[cursor.line].ensure_image_anchor()
            };
            self.images.bytes += image.bgra.len();
            self.images.placements.push(Placement {
                token: NEXT_PLACEMENT.fetch_add(1, Ordering::Relaxed),
                parent,
                delta_x,
                delta_y,
                anchor,
                column: cursor.column.0 as u16,
                image,
                kitty: true,
                kitty_id: Some(id),
                z_index,
                placement_id,
                layer,
                pixel_width,
                pixel_height,
            });
            if !preserve_cursor && !relative {
                let rows = pixel_height
                    .div_ceil(u32::from(self.size.cell_height_px.max(1)))
                    .min(u32::from(self.size.rows));
                for _ in 1..rows {
                    self.terminal.lock().linefeed();
                }
                let cols = pixel_width
                    .div_ceil(u32::from(self.size.cell_width_px.max(1)))
                    .min(u32::from(self.size.cols));
                self.terminal.lock().move_forward(cols as usize);
            }
            return answer("OK");
        }
        if !matches!(action, "t" | "T" | "q")
            || header
                .fields
                .iter()
                .enumerate()
                .any(|(key, v)| v.is_some() && !b"aiqfsvmotCzcrp".contains(&(key as u8)))
        {
            return unsupported(frames);
        }
        if action == "t" && (id.is_none() || b"Czcrp".iter().any(|key| header.get(*key).is_some()))
        {
            return unsupported(frames);
        }
        if !matches!(header.get(b'f').unwrap_or("32"), "24" | "32" | "100") {
            return unsupported(frames);
        }
        let preserve_cursor = match header.get(b'C').unwrap_or("0") {
            "0" => false,
            "1" => true,
            _ => return answer("EINVAL:invalid cursor option"),
        };
        let z_index = match header.get(b'z').map(str::parse::<i32>).transpose() {
            Ok(value) => value.unwrap_or(0),
            Err(_) => return answer("EINVAL:invalid layer"),
        };
        let layer = kitty_layer(z_index);
        let (width, height, mut rgba) = match decode_kitty_frame(&header, frames) {
            Ok(decoded) => decoded,
            Err(message) => return answer(message),
        };
        if action == "q" {
            return answer("OK");
        }
        let cells = |key, cell_px: u16, natural| -> Option<u32> {
            match header.get(key) {
                None => Some(natural),
                Some(value) => value
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n > 0)
                    .and_then(|n| n.checked_mul(u32::from(cell_px.max(1))))
                    .filter(|n| *n <= crate::media::MAX_DIMENSION),
            }
        };
        let (Some(pixel_width), Some(pixel_height)) = (
            cells(b'c', self.size.cell_width_px, width),
            cells(b'r', self.size.cell_height_px, height),
        ) else {
            return answer("E2BIG:invalid placement size");
        };
        let storage_cost =
            rgba.len()
                .saturating_mul(if id.is_some() && action == "T" { 2 } else { 1 });
        if !self.images.has_room(storage_cost) {
            {
                let term = self.terminal.lock();
                self.images
                    .collect(term.primary_grid(), term.alternate_grid());
            }
        }
        let replaced_bytes = self
            .images
            .placements
            .iter()
            .filter(|p| id.is_some() && p.kitty_id == id)
            .map(|p| p.image.bgra.len())
            .sum::<usize>();
        let replaced_count = self
            .images
            .placements
            .iter()
            .filter(|p| id.is_some() && p.kitty_id == id)
            .count();
        let replaced_asset = id
            .and_then(|id| self.images.kitty_assets.get(&id))
            .map_or(0, |image| image.bgra.len());
        if (action == "T"
            && self.images.placements.len().saturating_sub(replaced_count) >= MAX_PLACEMENTS)
            || (id.is_some()
                && replaced_asset == 0
                && self.images.kitty_assets.len() >= MAX_PLACEMENTS)
            || self
                .images
                .bytes
                .saturating_sub(replaced_bytes)
                .saturating_add(self.images.kitty_asset_bytes.saturating_sub(replaced_asset))
                .saturating_add(storage_cost)
                > MAX_STORED_BYTES
        {
            return answer("E2BIG:graphics storage limit");
        }
        if let Some(id) = id {
            self.images.remove_kitty(id, None, true);
        }
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let image = Arc::new(VtImagePixels {
            generation: NEXT_IMAGE_GENERATION.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            bgra: rgba.into_boxed_slice(),
        });
        if let Some(id) = id {
            self.images.kitty_asset_bytes += image.bgra.len();
            self.images.kitty_assets.insert(id, image.clone());
        }
        if action == "t" {
            return answer("OK");
        }
        let cursor = self.terminal.lock().grid().cursor.point;
        let anchor = self.terminal.lock().grid_mut()[cursor.line].ensure_image_anchor();
        self.images.bytes += image.bgra.len();
        self.images.placements.push(Placement {
            token: NEXT_PLACEMENT.fetch_add(1, Ordering::Relaxed),
            parent: None,
            delta_x: 0,
            delta_y: 0,
            anchor,
            column: cursor.column.0 as u16,
            image,
            kitty: true,
            kitty_id: id,
            z_index,
            placement_id,
            layer,
            pixel_width,
            pixel_height,
        });
        if !preserve_cursor {
            let rows = pixel_height
                .div_ceil(u32::from(self.size.cell_height_px.max(1)))
                .min(u32::from(self.size.rows));
            for _ in 1..rows {
                self.terminal.lock().linefeed();
            }
            let cols = pixel_width
                .div_ceil(u32::from(self.size.cell_width_px.max(1)))
                .min(u32::from(self.size.cols));
            self.terminal.lock().move_forward(cols as usize);
        }
        answer("OK")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TerminalGridSize;
    use alacritty_terminal::grid::Scroll;

    const SIXEL: &[u8] = b"\x1bP0;1q#1;2;100;0;0!3@\x1b\\";

    fn term() -> AlacrittyCore {
        AlacrittyCore::new(
            TerminalGridSize {
                cols: 20,
                rows: 4,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            20,
        )
        .unwrap()
    }

    #[test]
    fn anchors_follow_scrolling_and_do_not_leak_across_screens() {
        let mut vt = term();
        vt.feed(b"\x1b[2;4H");
        vt.feed(SIXEL);
        let old = vt.snapshot();
        assert_eq!(
            (old.images[0].viewport_col, old.images[0].viewport_row),
            (3, 1)
        );
        let pixel = old.images[0].pixels.clone();
        vt.feed(b"\x1b[Hchanged");
        assert_eq!(
            vt.snapshot().images.len(),
            1,
            "text is drawn above the image"
        );
        vt.feed(b"\x1b[2;4r\x1b[4;1H\n");
        let shifted = vt.snapshot();
        assert!(
            shifted.images.is_empty(),
            "the top of the scrolling region was removed"
        );
        // The top row stays fixed when only a subregion scrolls.
        vt.feed(b"\x1b[r\x1b[H");
        vt.feed(SIXEL);
        vt.feed(b"\x1b[?1049h");
        assert!(vt.snapshot().images.is_empty());
        vt.feed(SIXEL);
        assert_eq!(vt.snapshot().images.len(), 1);
        vt.feed(b"\x1b[?1049l");
        assert!(!vt.snapshot().images.is_empty());
        vt.feed(b"\x1b[2J");
        assert!(vt.snapshot().images.is_empty());
        assert_eq!(
            &pixel.bgra[..4],
            &[0, 0, 255, 255],
            "old snapshot remains valid"
        );
    }

    #[test]
    fn anchors_follow_rows_into_scrollback_and_are_not_resurrected() {
        let mut vt = term();
        vt.feed(SIXEL);
        vt.feed(b"\r\n1\r\n2\r\n3\r\n4\r\n5");
        assert!(vt.snapshot().images.is_empty());
        vt.scroll(Scroll::Top);
        assert_eq!(vt.snapshot().images[0].viewport_row, 0);
        vt.clear_scrollback();
        assert!(vt.snapshot().images.is_empty());
        vt.feed(b"\r\n6\r\n7\r\n8\r\n9\r\n10");
        vt.scroll(Scroll::Top);
        assert!(vt.snapshot().images.is_empty());
    }

    #[test]
    fn placement_budget_is_bounded_and_reclaimed_after_screen_erase() {
        let mut vt = term();
        for _ in 0..MAX_PLACEMENTS + 1 {
            vt.feed(SIXEL);
        }
        assert_eq!(vt.snapshot().images.len(), MAX_PLACEMENTS);
        assert!(!vt.images.has_room(0));
        vt.feed(b"\x1b[2J\x1b[H");
        assert!(vt.snapshot().images.is_empty());
        vt.feed(SIXEL);
        assert_eq!(vt.snapshot().images.len(), 1);
        assert_eq!(vt.images.placements.len(), 1);
        assert!(!vt.images.has_room(MAX_STORED_BYTES));
    }

    #[test]
    fn subregion_scroll_moves_the_anchored_row() {
        let mut vt = term();
        vt.feed(b"\x1b[3;5H");
        vt.feed(SIXEL);
        vt.feed(b"\x1b[2;4r\x1b[4;1H\n");
        let frame = vt.snapshot();
        assert_eq!(
            (frame.images[0].viewport_col, frame.images[0].viewport_row),
            (4, 1)
        );
    }
    #[test]
    fn kitty_relative_chains_reject_cycles_and_follow_deletion() {
        let mut vt = term();
        vt.feed(b"\x1b_Ga=T,i=1,p=1,f=32,s=1,v=1,C=1;/wAA/w==\x1b\\");
        vt.feed(b"\x1b_Ga=t,i=2,f=32,s=1,v=1;AP8A/w==\x1b\\");
        let original_cursor = vt.term_handle().lock().grid().cursor.point;
        for n in 2..=10 {
            let wire = format!(
                "\x1b_Ga=p,i=2,p={n},P={},Q={},H=1,V=0\x1b\\",
                if n == 2 { 1 } else { 2 },
                n - 1
            );
            let reply = vt.feed(wire.as_bytes());
            assert!(String::from_utf8_lossy(&reply.pty_replies).contains("OK"));
        }
        assert_eq!(vt.term_handle().lock().grid().cursor.point, original_cursor);
        assert_eq!(vt.snapshot().images.len(), 10);
        let cycle = vt.feed(b"\x1b_Ga=p,i=1,p=1,P=2,Q=10\x1b\\");
        assert!(String::from_utf8_lossy(&cycle.pty_replies).contains("ECYCLE"));
        assert_eq!(vt.snapshot().images.len(), 10);
        vt.feed(b"\x1b_Ga=d,d=I,i=1,p=1\x1b\\");
        assert!(vt.snapshot().images.is_empty());
        assert!(!vt.images.kitty_assets.contains_key(&2));
        vt.feed(b"\x1b_Ga=t,i=2,f=32,s=1,v=1;AP8A/w==\x1b\\");
        let missing = vt.feed(b"\x1b_Ga=p,i=2,p=8,P=1,Q=1\x1b\\");
        assert!(String::from_utf8_lossy(&missing.pty_replies).contains("ENOPARENT"));
    }

    #[test]
    fn kitty_relative_child_can_be_visible_when_parent_is_in_history() {
        let mut vt = term();
        vt.feed(b"\x1b_Ga=T,i=1,p=1,f=32,s=1,v=1,C=1;/wAA/w==\x1b\\");
        vt.feed(b"\x1b_Ga=t,i=2,f=32,s=1,v=1;AP8A/w==\x1b\\");
        vt.feed(b"\x1b_Ga=p,i=2,p=2,P=1,Q=1,H=2,V=2\x1b\\");
        vt.feed(b"\r\n1\r\n2\r\n3\r\n4");
        let snapshot = vt.snapshot();
        assert_eq!(snapshot.images.len(), 1);
        assert_eq!(
            (
                snapshot.images[0].viewport_col,
                snapshot.images[0].viewport_row
            ),
            (2, 1)
        );
    }

    #[test]
    fn kitty_delete_by_placement_preserves_other_placements_and_asset() {
        let mut vt = term();
        vt.feed(b"\x1b_Ga=t,i=8,f=32,s=1,v=1;/wAA/w==\x1b\\");
        vt.feed(b"\x1b_Ga=p,i=8,p=1,C=1\x1b\\\x1b_Ga=p,i=8,p=2,C=1\x1b\\");
        assert_eq!(vt.snapshot().images.len(), 2);
        vt.feed(b"\x1b_Ga=d,d=I,i=8,p=1\x1b\\");
        assert_eq!(vt.snapshot().images.len(), 1);
        vt.feed(b"\x1b_Ga=p,i=8,p=3,C=1\x1b\\");
        assert_eq!(vt.snapshot().images.len(), 2);
        vt.feed(b"\x1b_Ga=d,d=I,i=8\x1b\\");
        assert!(vt.snapshot().images.is_empty());
        let reply = vt.feed(b"\x1b_Ga=p,i=8,p=3,C=1\x1b\\");
        assert!(String::from_utf8_lossy(&reply.pty_replies).contains("ENOENT"));
    }
}
