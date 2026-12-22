//! Procedural GPU device-pixel-snapped renderer for TUI Box Drawing (`U+2500..=U+257F`),
//! Block Elements (`U+2580..=U+259F`), and Braille Patterns (`U+2800..=U+28FF`).
//!
//! Coordinates are quantized in physical device pixels (`scale_factor`) before converting back
//! to GPUI `Pixels`, and stroke thickness is derived from the nominal `cell_w` so neighboring
//! fractional-width cells join with identical thickness and zero inter-cell seams.

use gpui::{Bounds, Hsla, PaintQuad, fill, point, px};

/// `(left, up, right, down)` arm styles: `0 = none`, `1 = light`, `2 = heavy`, `3 = double`.
const BOX_ARMS: [(u8, u8, u8, u8); 128] = [
    // 2500..250F
    (1, 0, 1, 0), // 2500 ─
    (2, 0, 2, 0), // 2501 ━
    (0, 1, 0, 1), // 2502 │
    (0, 2, 0, 2), // 2503 ┃
    (0, 0, 0, 0), // 2504 ┄ (dashed)
    (0, 0, 0, 0), // 2505 ┅ (dashed)
    (0, 0, 0, 0), // 2506 ┆ (dashed)
    (0, 0, 0, 0), // 2507 ┇ (dashed)
    (0, 0, 0, 0), // 2508 ┈ (dashed)
    (0, 0, 0, 0), // 2509 ┉ (dashed)
    (0, 0, 0, 0), // 250A ┊ (dashed)
    (0, 0, 0, 0), // 250B ┋ (dashed)
    (0, 0, 1, 1), // 250C ┌
    (0, 0, 2, 1), // 250D ┍
    (0, 0, 1, 2), // 250E ┎
    (0, 0, 2, 2), // 250F ┏
    // 2510..251F
    (1, 0, 0, 1), // 2510 ┐
    (2, 0, 0, 1), // 2511 ┑
    (1, 0, 0, 2), // 2512 ┒
    (2, 0, 0, 2), // 2513 ┓
    (0, 1, 1, 0), // 2514 └
    (0, 1, 2, 0), // 2515 ┕
    (0, 2, 1, 0), // 2516 ┖
    (0, 2, 2, 0), // 2517 ┗
    (1, 1, 0, 0), // 2518 ┘
    (2, 1, 0, 0), // 2519 ┙
    (1, 2, 0, 0), // 251A ┚
    (2, 2, 0, 0), // 251B ┛
    (0, 1, 1, 1), // 251C ├
    (0, 1, 2, 1), // 251D ┝
    (0, 2, 1, 1), // 251E ┞
    (0, 1, 1, 2), // 251F ┟
    // 2520..252F
    (0, 2, 1, 2), // 2520 ┠
    (0, 2, 2, 1), // 2521 ┡
    (0, 1, 2, 2), // 2522 ┢
    (0, 2, 2, 2), // 2523 ┣
    (1, 1, 0, 1), // 2524 ┤
    (2, 1, 0, 1), // 2525 ┥
    (1, 2, 0, 1), // 2526 ┦
    (1, 1, 0, 2), // 2527 ┧
    (1, 2, 0, 2), // 2528 ┨
    (2, 2, 0, 1), // 2529 ┩
    (2, 1, 0, 2), // 252A ┪
    (2, 2, 0, 2), // 252B ┫
    (1, 0, 1, 1), // 252C ┬
    (2, 0, 1, 1), // 252D ┭
    (1, 0, 2, 1), // 252E ┮
    (2, 0, 2, 1), // 252F ┯
    // 2530..253F
    (1, 0, 1, 2), // 2530 ┰
    (2, 0, 1, 2), // 2531 ┱
    (1, 0, 2, 2), // 2532 ┲
    (2, 0, 2, 2), // 2533 ┳
    (1, 1, 1, 0), // 2534 ┴
    (2, 1, 1, 0), // 2535 ┵
    (1, 1, 2, 0), // 2536 ┶
    (2, 1, 2, 0), // 2537 ┷
    (1, 2, 1, 0), // 2538 ┸
    (2, 2, 1, 0), // 2539 ┹
    (1, 2, 2, 0), // 253A ┺
    (2, 2, 2, 0), // 253B ┻
    (1, 1, 1, 1), // 253C ┼
    (2, 1, 1, 1), // 253D ┽
    (1, 1, 2, 1), // 253E ┾
    (2, 1, 2, 1), // 253F ┿
    // 2540..254F
    (1, 2, 1, 1), // 2540 ╀
    (1, 1, 1, 2), // 2541 ╁
    (1, 2, 1, 2), // 2542 ╂
    (2, 2, 1, 1), // 2543 ╃
    (1, 2, 2, 1), // 2544 ╄
    (2, 1, 1, 2), // 2545 ╅
    (1, 1, 2, 2), // 2546 ╆
    (2, 2, 2, 1), // 2547 ╇
    (2, 1, 2, 2), // 2548 ╈
    (2, 2, 1, 2), // 2549 ╉
    (1, 2, 2, 2), // 254A ╊
    (2, 2, 2, 2), // 254B ╋
    (0, 0, 0, 0), // 254C ╌ (dashed)
    (0, 0, 0, 0), // 254D ╍ (dashed)
    (0, 0, 0, 0), // 254E ╎ (dashed)
    (0, 0, 0, 0), // 254F ╏ (dashed)
    // 2550..255F (double)
    (3, 0, 3, 0), // 2550 ═
    (0, 3, 0, 3), // 2551 ║
    (0, 0, 3, 1), // 2552 ╒
    (0, 0, 1, 3), // 2553 ╓
    (0, 0, 3, 3), // 2554 ╔
    (3, 0, 0, 1), // 2555 ╕
    (1, 0, 0, 3), // 2556 ╖
    (3, 0, 0, 3), // 2557 ╗
    (0, 1, 3, 0), // 2558 ╘
    (0, 3, 1, 0), // 2559 ╙
    (0, 3, 3, 0), // 255A ╚
    (3, 1, 0, 0), // 255B ╛
    (1, 3, 0, 0), // 255C ╜
    (3, 3, 0, 0), // 255D ╝
    (0, 1, 3, 1), // 255E ╞
    (0, 3, 1, 3), // 255F ╟
    // 2560..256F
    (0, 3, 3, 3), // 2560 ╠
    (3, 1, 0, 1), // 2561 ╡
    (1, 3, 0, 3), // 2562 ╢
    (3, 3, 0, 3), // 2563 ╣
    (3, 0, 3, 1), // 2564 ╤
    (1, 0, 1, 3), // 2565 ╥
    (3, 0, 3, 3), // 2566 ╦
    (3, 1, 3, 0), // 2567 ╧
    (1, 3, 1, 0), // 2568 ╨
    (3, 3, 3, 0), // 2569 ╩
    (3, 1, 3, 1), // 256A ╪
    (1, 3, 1, 3), // 256B ╫
    (3, 3, 3, 3), // 256C ╬
    (0, 0, 0, 0), // 256D ╭ (arc)
    (0, 0, 0, 0), // 256E ╮ (arc)
    (0, 0, 0, 0), // 256F ╯ (arc)
    // 2570..257F
    (0, 0, 0, 0), // 2570 ╰ (arc)
    (0, 0, 0, 0), // 2571 ╱ (diag)
    (0, 0, 0, 0), // 2572 ╲ (diag)
    (0, 0, 0, 0), // 2573 ╳ (diag)
    (1, 0, 0, 0), // 2574 ╴
    (0, 1, 0, 0), // 2575 ╵
    (0, 0, 1, 0), // 2576 ╶
    (0, 0, 0, 1), // 2577 ╷
    (2, 0, 0, 0), // 2578 ╸
    (0, 2, 0, 0), // 2579 ╹
    (0, 0, 2, 0), // 257A ╺
    (0, 0, 0, 2), // 257B ╻
    (1, 0, 2, 0), // 257C ╼
    (0, 1, 0, 2), // 257D ╽
    (2, 0, 1, 0), // 257E ╾
    (0, 2, 0, 1), // 257F ╿
];

/// Returns `Some(ch)` if `s` is a single Unicode character handled procedurally on the GPU cell grid.
#[must_use]
pub fn is_procedural_cell_glyph(s: &str) -> Option<char> {
    let mut chars = s.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    matches!(ch, '\u{2500}'..='\u{259F}' | '\u{2800}'..='\u{28FF}').then_some(ch)
}

/// Returns `true` when consecutive identical cells can be merged into one continuous horizontal
/// span with identical vertical geometry and zero inter-cell seams.
#[must_use]
pub const fn is_horizontally_coalesceable(ch: char) -> bool {
    matches!(
        ch,
        '\u{2500}' // ─
        | '\u{2501}' // ━
        | '\u{2550}' // ═
        | '\u{2580}' // ▀
        | '\u{2581}'..='\u{2588}' // ▁..█
        | '\u{2591}'..='\u{2593}' // ░▒▓
        | '\u{2594}' // ▔
    )
}

#[inline]
fn push_dev_rect(
    out: &mut Vec<PaintQuad>,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    scale: f32,
    color: Hsla,
) {
    let rx0 = x0.round();
    let ry0 = y0.round();
    let rx1 = x1.round();
    let ry1 = y1.round();
    if rx1 > rx0 && ry1 > ry0 {
        out.push(fill(
            Bounds::from_corners(
                point(px(rx0 / scale), px(ry0 / scale)),
                point(px(rx1 / scale), px(ry1 / scale)),
            ),
            color,
        ));
    }
}

/// Emits device-pixel-snapped `PaintQuad`s filling the exact cell span `[x0_raw, x1_raw] × [y0_raw, y1_raw]`.
#[allow(clippy::too_many_arguments)]
pub fn emit_procedural_cell_quads(
    ch: char,
    x0_raw: f32,
    y0_raw: f32,
    x1_raw: f32,
    y1_raw: f32,
    nominal_cell_w: f32,
    scale_factor: f32,
    color: Hsla,
    out: &mut Vec<PaintQuad>,
) {
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let x0 = (x0_raw * scale).round();
    let y0 = (y0_raw * scale).round();
    let x1 = (x1_raw * scale).round().max(x0 + 1.0);
    let y1 = (y1_raw * scale).round().max(y0 + 1.0);
    let w = x1 - x0;
    let h = y1 - y0;
    let light = (nominal_cell_w * scale / 8.0).round().max(1.0);

    let code = ch as u32;
    if (0x2500..=0x257F).contains(&code) {
        emit_box_drawing(code, x0, y0, x1, y1, light, scale, color, out);
    } else if (0x2580..=0x259F).contains(&code) {
        emit_block_element(code, x0, y0, x1, y1, w, h, scale, color, out);
    } else if (0x2800..=0x28FF).contains(&code) {
        emit_braille(code, x0, y0, w, h, scale, color, out);
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_box_drawing(
    code: u32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    light: f32,
    scale: f32,
    color: Hsla,
    out: &mut Vec<PaintQuad>,
) {
    let w = x1 - x0;
    let h = y1 - y0;
    let heavy = light * 2.0;

    // 1) Dashed horizontal & vertical lines
    let dashed: Option<(bool, usize, f32)> = match code {
        0x2504 => Some((true, 3, light)),
        0x2505 => Some((true, 3, heavy)),
        0x2506 => Some((false, 3, light)),
        0x2507 => Some((false, 3, heavy)),
        0x2508 => Some((true, 4, light)),
        0x2509 => Some((true, 4, heavy)),
        0x250A => Some((false, 4, light)),
        0x250B => Some((false, 4, heavy)),
        0x254C => Some((true, 2, light)),
        0x254D => Some((true, 2, heavy)),
        0x254E => Some((false, 2, light)),
        0x254F => Some((false, 2, heavy)),
        _ => None,
    };
    if let Some((horiz, count, thick)) = dashed {
        if horiz {
            let hy = y0 + ((h - thick) * 0.5).round();
            let step = w / (count as f32);
            let seg_w = (step * 0.62).round().max(1.0);
            for i in 0..count {
                let sx = (x0 + step * (i as f32) + (step - seg_w) * 0.5).round();
                push_dev_rect(out, sx, hy, (sx + seg_w).min(x1), hy + thick, scale, color);
            }
        } else {
            let vx = x0 + ((w - thick) * 0.5).round();
            let step = h / (count as f32);
            let seg_h = (step * 0.62).round().max(1.0);
            for i in 0..count {
                let sy = (y0 + step * (i as f32) + (step - seg_h) * 0.5).round();
                push_dev_rect(out, vx, sy, vx + thick, (sy + seg_h).min(y1), scale, color);
            }
        }
        return;
    }

    // 2) Rounded corners (`╭ ╮ ╯ ╰`)
    if (0x256D..=0x2570).contains(&code) {
        let t = light;
        let vx = x0 + ((w - t) * 0.5).round();
        let hy = y0 + ((h - t) * 0.5).round();
        let step = (2.0 * light).min(((w.min(h)) * 0.25).floor().max(1.0));
        match code {
            0x256D => {
                push_dev_rect(out, vx + step, hy, x1, hy + t, scale, color);
                push_dev_rect(out, vx, hy + step, vx + t, y1, scale, color);
                for s in 1..(step as usize) {
                    let off = s as f32;
                    push_dev_rect(
                        out,
                        vx + step - off,
                        hy + off,
                        vx + step - off + t,
                        hy + off + t,
                        scale,
                        color,
                    );
                }
                if step == 1.0 {
                    push_dev_rect(out, vx, hy + 1.0, vx + t, hy + 1.0 + t, scale, color);
                }
            }
            0x256E => {
                push_dev_rect(out, x0, hy, vx + t - step, hy + t, scale, color);
                push_dev_rect(out, vx, hy + step, vx + t, y1, scale, color);
                for s in 1..(step as usize) {
                    let off = s as f32;
                    push_dev_rect(
                        out,
                        vx - step + off,
                        hy + off,
                        vx - step + off + t,
                        hy + off + t,
                        scale,
                        color,
                    );
                }
            }
            0x256F => {
                push_dev_rect(out, x0, hy, vx + t - step, hy + t, scale, color);
                push_dev_rect(out, vx, y0, vx + t, hy + t - step, scale, color);
                for s in 1..(step as usize) {
                    let off = s as f32;
                    push_dev_rect(
                        out,
                        vx - step + off,
                        hy - off,
                        vx - step + off + t,
                        hy - off + t,
                        scale,
                        color,
                    );
                }
            }
            0x2570 => {
                push_dev_rect(out, vx + step, hy, x1, hy + t, scale, color);
                push_dev_rect(out, vx, y0, vx + t, hy + t - step, scale, color);
                for s in 1..(step as usize) {
                    let off = s as f32;
                    push_dev_rect(
                        out,
                        vx + step - off,
                        hy - off,
                        vx + step - off + t,
                        hy - off + t,
                        scale,
                        color,
                    );
                }
            }
            _ => {}
        }
        return;
    }

    // 3) Diagonals (`╱ ╲ ╳`)
    if (0x2571..=0x2573).contains(&code) {
        let steps = (h as usize).max(2);
        let draw_slash = code == 0x2571 || code == 0x2573;
        let draw_backslash = code == 0x2572 || code == 0x2573;
        for i in 0..steps {
            let py = y0 + (i as f32);
            let frac = ((i as f32) + 0.5) / (steps as f32);
            if draw_slash {
                let px_x = (x1 - frac * w).floor().clamp(x0, x1 - light);
                push_dev_rect(out, px_x, py, px_x + light, py + 1.0, scale, color);
            }
            if draw_backslash {
                let px_x = (x0 + frac * w).floor().clamp(x0, x1 - light);
                push_dev_rect(out, px_x, py, px_x + light, py + 1.0, scale, color);
            }
        }
        return;
    }

    // 4) Standard 4-arm table (`light = 1`, `heavy = 2`, `double = 3`)
    let (l, u, r, d) = BOX_ARMS[(code - 0x2500) as usize];
    if (l, u, r, d) == (0, 0, 0, 0) {
        return;
    }

    let hy_light = y0 + ((h - light) * 0.5).round();
    let vx_light = x0 + ((w - light) * 0.5).round();
    let hy_heavy = y0 + ((h - heavy) * 0.5).round();
    let vx_heavy = x0 + ((w - heavy) * 0.5).round();

    // Pure straight horizontal or vertical single/heavy spans emit one continuous fill
    if u == 0 && d == 0 && l == r && (l == 1 || l == 2) {
        let (hy, t) = if l == 2 {
            (hy_heavy, heavy)
        } else {
            (hy_light, light)
        };
        push_dev_rect(out, x0, hy, x1, hy + t, scale, color);
        return;
    }
    if l == 0 && r == 0 && u == d && (u == 1 || u == 2) {
        let (vx, t) = if u == 2 {
            (vx_heavy, heavy)
        } else {
            (vx_light, light)
        };
        push_dev_rect(out, vx, y0, vx + t, y1, scale, color);
        return;
    }

    let gap = if w >= 9.0 * light { 2.0 * light } else { light };
    let vx_d1 = (vx_light - light).max(x0);
    let vx_d2 = (vx_d1 + light + gap).min(x1 - light);
    let hy_d1 = (hy_light - light).max(y0);
    let hy_d2 = (hy_d1 + light + gap).min(y1 - light);

    if (l, u, r, d) == (3, 0, 3, 0) {
        push_dev_rect(out, x0, hy_d1, x1, hy_d1 + light, scale, color);
        push_dev_rect(out, x0, hy_d2, x1, hy_d2 + light, scale, color);
        return;
    }
    if (l, u, r, d) == (0, 3, 0, 3) {
        push_dev_rect(out, vx_d1, y0, vx_d1 + light, y1, scale, color);
        push_dev_rect(out, vx_d2, y0, vx_d2 + light, y1, scale, color);
        return;
    }

    match l {
        1 => {
            let end_x = if r == 3 {
                vx_d1 + light
            } else {
                vx_light + light
            };
            push_dev_rect(out, x0, hy_light, end_x, hy_light + light, scale, color);
        }
        2 => push_dev_rect(
            out,
            x0,
            hy_heavy,
            vx_heavy + heavy,
            hy_heavy + heavy,
            scale,
            color,
        ),
        3 => {
            let top_end = if u == 3 { vx_d1 + light } else { vx_d2 + light };
            let bot_end = if d == 3 { vx_d1 + light } else { vx_d2 + light };
            push_dev_rect(out, x0, hy_d1, top_end, hy_d1 + light, scale, color);
            push_dev_rect(out, x0, hy_d2, bot_end, hy_d2 + light, scale, color);
        }
        _ => {}
    }
    match r {
        1 => {
            let start_x = if l == 3 { vx_d2 } else { vx_light };
            push_dev_rect(out, start_x, hy_light, x1, hy_light + light, scale, color);
        }
        2 => push_dev_rect(out, vx_heavy, hy_heavy, x1, hy_heavy + heavy, scale, color),
        3 => {
            let top_start = if u == 3 { vx_d2 } else { vx_d1 };
            let bot_start = if d == 3 { vx_d2 } else { vx_d1 };
            push_dev_rect(out, top_start, hy_d1, x1, hy_d1 + light, scale, color);
            push_dev_rect(out, bot_start, hy_d2, x1, hy_d2 + light, scale, color);
        }
        _ => {}
    }
    match u {
        1 => {
            let end_y = if d == 3 {
                hy_d1 + light
            } else {
                hy_light + light
            };
            push_dev_rect(out, vx_light, y0, vx_light + light, end_y, scale, color);
        }
        2 => push_dev_rect(
            out,
            vx_heavy,
            y0,
            vx_heavy + heavy,
            hy_heavy + heavy,
            scale,
            color,
        ),
        3 => {
            let left_end = if l == 3 { hy_d1 + light } else { hy_d2 + light };
            let right_end = if r == 3 { hy_d1 + light } else { hy_d2 + light };
            push_dev_rect(out, vx_d1, y0, vx_d1 + light, left_end, scale, color);
            push_dev_rect(out, vx_d2, y0, vx_d2 + light, right_end, scale, color);
        }
        _ => {}
    }
    match d {
        1 => {
            let start_y = if u == 3 { hy_d2 } else { hy_light };
            push_dev_rect(out, vx_light, start_y, vx_light + light, y1, scale, color);
        }
        2 => push_dev_rect(out, vx_heavy, hy_heavy, vx_heavy + heavy, y1, scale, color),
        3 => {
            let left_start = if l == 3 { hy_d2 } else { hy_d1 };
            let right_start = if r == 3 { hy_d2 } else { hy_d1 };
            push_dev_rect(out, vx_d1, left_start, vx_d1 + light, y1, scale, color);
            push_dev_rect(out, vx_d2, right_start, vx_d2 + light, y1, scale, color);
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_block_element(
    code: u32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    w: f32,
    h: f32,
    scale: f32,
    color: Hsla,
    out: &mut Vec<PaintQuad>,
) {
    let xm = (x0 + w * 0.5).round();
    let ym = (y0 + h * 0.5).round();
    match code {
        0x2580 => push_dev_rect(out, x0, y0, x1, ym, scale, color),
        0x2581..=0x2588 => {
            let frac = ((code - 0x2580) as f32) / 8.0;
            let top = (y1 - h * frac).round().clamp(y0, y1 - 1.0);
            push_dev_rect(
                out,
                x0,
                if code == 0x2588 { y0 } else { top },
                x1,
                y1,
                scale,
                color,
            );
        }
        0x2589..=0x258F => {
            let eighths = 8 - (code - 0x2588);
            let right = (x0 + w * (eighths as f32) / 8.0)
                .round()
                .clamp(x0 + 1.0, x1);
            push_dev_rect(out, x0, y0, right, y1, scale, color);
        }
        0x2590 => push_dev_rect(out, xm, y0, x1, y1, scale, color),
        0x2591..=0x2593 => {
            let alpha = match code {
                0x2591 => 0.25,
                0x2592 => 0.50,
                _ => 0.75,
            };
            push_dev_rect(out, x0, y0, x1, y1, scale, color.opacity(alpha));
        }
        0x2594 => {
            let bot = (y0 + (h / 8.0).round().max(1.0)).min(y1);
            push_dev_rect(out, x0, y0, x1, bot, scale, color);
        }
        0x2595 => {
            let left = (x1 - (w / 8.0).round().max(1.0)).max(x0);
            push_dev_rect(out, left, y0, x1, y1, scale, color);
        }
        0x2596..=0x259F => {
            const QUAD_MASKS: [u8; 10] = [
                0b0100, // 2596 ▖
                0b1000, // 2597 ▗
                0b0001, // 2598 ▘
                0b1101, // 2599 ▙
                0b1001, // 259A ▚
                0b0111, // 259B ▛
                0b1011, // 259C ▜
                0b0010, // 259D ▝
                0b0110, // 259E ▞
                0b1110, // 259F ▟
            ];
            let mask = QUAD_MASKS[(code - 0x2596) as usize];
            if mask & 0b0001 != 0 {
                push_dev_rect(out, x0, y0, xm, ym, scale, color);
            }
            if mask & 0b0010 != 0 {
                push_dev_rect(out, xm, y0, x1, ym, scale, color);
            }
            if mask & 0b0100 != 0 {
                push_dev_rect(out, x0, ym, xm, y1, scale, color);
            }
            if mask & 0b1000 != 0 {
                push_dev_rect(out, xm, ym, x1, y1, scale, color);
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_braille(
    code: u32,
    x0: f32,
    y0: f32,
    w: f32,
    h: f32,
    scale: f32,
    color: Hsla,
    out: &mut Vec<PaintQuad>,
) {
    let bits = (code - 0x2800) as u8;
    if bits == 0 {
        return;
    }
    let dot_w = (w * 0.24).round().clamp(1.0, 2.0 * scale);
    let dot_h = (h * 0.14).round().clamp(1.0, 2.0 * scale);
    let col_x = [
        (x0 + w * 0.28 - dot_w * 0.5).round(),
        (x0 + w * 0.72 - dot_w * 0.5).round(),
    ];
    let row_y = [
        (y0 + h * 0.14 - dot_h * 0.5).round(),
        (y0 + h * 0.38 - dot_h * 0.5).round(),
        (y0 + h * 0.62 - dot_h * 0.5).round(),
        (y0 + h * 0.86 - dot_h * 0.5).round(),
    ];
    const DOT_MAP: [(u8, usize, usize); 8] = [
        (0x01, 0, 0),
        (0x02, 0, 1),
        (0x04, 0, 2),
        (0x08, 1, 0),
        (0x10, 1, 1),
        (0x20, 1, 2),
        (0x40, 0, 3),
        (0x80, 1, 3),
    ];
    for (mask, cx_i, ry_i) in DOT_MAP {
        if bits & mask != 0 {
            let dx = col_x[cx_i];
            let dy = row_y[ry_i];
            push_dev_rect(out, dx, dy, dx + dot_w, dy + dot_h, scale, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Pixels;

    #[test]
    fn adjacent_horizontal_and_vertical_box_characters_connect_even_on_fractional_cells_and_hidpi()
    {
        let color: Hsla = gpui::white();
        // Fractional cell width (exact `'m'` advance) across 1.0x and 1.5x HiDPI scales
        let cw = 8.42_f32;
        let ch = 19.0_f32;

        for scale in [1.0_f32, 1.5, 2.0] {
            let mut q_tl = Vec::new();
            let mut q_h = Vec::new();
            let mut q_tr = Vec::new();
            emit_procedural_cell_quads('┌', 0.0, 0.0, cw, ch, cw, scale, color, &mut q_tl);
            emit_procedural_cell_quads('─', cw, 0.0, cw * 4.0, ch, cw, scale, color, &mut q_h);
            emit_procedural_cell_quads(
                '┐',
                cw * 4.0,
                0.0,
                cw * 5.0,
                ch,
                cw,
                scale,
                color,
                &mut q_tr,
            );

            let tl_right_edge = q_tl
                .iter()
                .map(|q| q.bounds.origin.x + q.bounds.size.width)
                .fold(px(0.0), Pixels::max);
            let h_left_edge = q_h[0].bounds.origin.x;
            let h_right_edge = q_h[0].bounds.origin.x + q_h[0].bounds.size.width;
            let tr_left_edge = q_tr
                .iter()
                .map(|q| q.bounds.origin.x)
                .fold(px(999.0), Pixels::min);

            assert!(((tl_right_edge - h_left_edge) / px(1.0)).abs() < 1e-5);
            assert!(((h_right_edge - tr_left_edge) / px(1.0)).abs() < 1e-5);

            // Vertical `│` on row 1 below `┌` on row 0
            let mut q_v = Vec::new();
            emit_procedural_cell_quads('│', 0.0, ch, cw, ch * 2.0, cw, scale, color, &mut q_v);
            let tl_bottom_edge = q_tl
                .iter()
                .map(|q| q.bounds.origin.y + q.bounds.size.height)
                .fold(px(0.0), Pixels::max);
            let v_top_edge = q_v[0].bounds.origin.y;
            assert!(((tl_bottom_edge - v_top_edge) / px(1.0)).abs() < 1e-5);
        }
    }
}
