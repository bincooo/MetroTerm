//! Strict monospace terminal font & cell-grid metrics engine.
//!
//! Implements the 4 core monospace invariants shared with `OxideTerm`:
//! 1. **Exact `'m'` glyph advance & stride-locked shaping (`1 * cell_w` / `2 * cell_w`)**:
//!    Measures `cell_w` directly via `TextSystem::advance(font_id, font_size, 'm')` so primary
//!    runs match `apply_force_width_to_layout` without hitting GPUI's `1px` snap threshold, and
//!    segments mixed runs by cell stride (`1` vs `2` columns) so every `shape_line` call receives
//!    an exact `Some(stride * cell_w)`.
//! 2. **Bundled true-monospace font family + strict non-proportional fallback stack**:
//!    Embeds 4 styles (`Regular`, `Bold`, `Oblique`, `BoldOblique`) of `DejaVu Sans Mono` and
//!    `RobotoMono Nerd Font Mono` via `TextSystem::add_fonts`, places bundled Latin monospace
//!    ahead of all CJK/symbol fallbacks, and blocks proportional CJK/UI fonts
//!    (`Noto Sans CJK SC`, `WenQuanYi Zen Hei`, etc.) from polluting 1-column symbol metrics.
//!    The bundled Nerd Font guarantees Nerd Font / Private Use Area icons render even when
//!    the host has no Nerd Font installed.
//! 3. **Cross-font baseline compensation (`aligned_run_position_y`) & device-pixel row snapping**:
//!    Derives `cell_h` from natural `(primary_ascent + primary_descent) * line_height_ratio`
//!    snapped to physical device pixels (`scale_factor`), and cancels per-run fallback ascent/descent
//!    deltas so Latin, CJK, Nerd Font icons, and superscripts share one exact row baseline.
//! 4. **Explicit OpenType ligature suppression (`liga=0, clig=0, calt=0`)**:
//!    Disables standard, contextual, and programming ligatures by default via `terminal_font_features`
//!    so multi-character operators (`->`, `!=`, `--`) never collapse across cell boundaries.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use gpui::{
    App, Bounds, Font, FontFallbacks, FontFeatures, FontId, FontStyle, FontWeight, Pixels,
    SharedString, TextRun, TextSystem, Window, point, px,
};
use term_vt::VtCellMetric;

use crate::box_drawing;

/// Embedded 4-style true monospace font family guaranteed to be present on every host.
pub const BUNDLED_TERMINAL_FONT_FAMILY: &str = "DejaVu Sans Mono";

/// Embedded Nerd Font fallback face, so Private Use Area icon code points (Claude,
/// Font Awesome, Octicons, Codicons, Material Design, Powerline, …) render even when
/// the host has no Nerd Font installed. It carries Latin glyphs as well: GPUI only
/// accepts faces with an `m` glyph into a fallback chain.
pub const BUNDLED_NERD_FONT_FAMILY: &str = "RobotoMono Nerd Font Mono";

/// Default natural `(ascent + |descent|)` line-height multiplier for terminal rows.
pub const DEFAULT_TERMINAL_LINE_HEIGHT_MULTIPLIER: f32 = 1.18;

/// Default terminal ligature policy (`false` = strict 1-glyph-per-cell grid).
pub const DEFAULT_TERMINAL_FONT_LIGATURES: bool = false;

const DEJAVU_MONO_REGULAR: &[u8] =
    include_bytes!("../assets/fonts/dejavu-sans-mono/DejaVuSansMono.ttf");
const DEJAVU_MONO_BOLD: &[u8] =
    include_bytes!("../assets/fonts/dejavu-sans-mono/DejaVuSansMono-Bold.ttf");
const DEJAVU_MONO_OBLIQUE: &[u8] =
    include_bytes!("../assets/fonts/dejavu-sans-mono/DejaVuSansMono-Oblique.ttf");
const DEJAVU_MONO_BOLD_OBLIQUE: &[u8] =
    include_bytes!("../assets/fonts/dejavu-sans-mono/DejaVuSansMono-BoldOblique.ttf");
const ROBOTO_MONO_NERD_FONT: &[u8] =
    include_bytes!("../assets/fonts/roboto-mono-nerd-font-mono/RobotoMonoNerdFontMono-Regular.ttf");

const PREFERRED_LATIN_MONO_FAMILIES: &[&str] = &[
    "Maple Mono",
    "Maple Mono NF CN",
    "JetBrains Mono",
    "JetBrainsMono Nerd Font",
    "RobotoMono Nerd Font",
    "Cascadia Mono",
    "Cascadia Code",
    "Fira Code",
    "SF Mono",
    "Menlo",
    "Ubuntu Mono",
    BUNDLED_TERMINAL_FONT_FAMILY,
    "Liberation Mono",
    "Noto Sans Mono",
    "Source Code Pro",
    "Hack",
    "Consolas",
];

const CURATED_MONOSPACE_FALLBACKS: &[&str] = &[
    // 1) Bundled Latin monospace MUST precede CJK and symbol fallbacks so 1-col symbols
    //    (`¹²³⁴`, `↑↓←→`, math, Greek, Cyrillic) never fall through to CJK faces.
    BUNDLED_TERMINAL_FONT_FAMILY,
    // 2) Strict 2:1 CJK monospace faces
    "Maple Mono NF CN",
    "Maple Mono SC NF",
    "Sarasa Term SC",
    "Sarasa Mono SC",
    "Noto Sans Mono CJK SC",
    "Noto Sans Mono CJK TC",
    "Noto Sans Mono CJK JP",
    "WenQuanYi Micro Hei Mono",
    "Source Han Sans HW SC",
    // 3) Nerd Font & technical monospace symbol faces
    "JetBrainsMono Nerd Font",
    "JetBrains Mono",
    "MesloLGS Nerd Font Mono",
    "Symbols Nerd Font Mono",
    "Symbols Nerd Font",
    "Cascadia Mono",
    "SF Mono",
    "Menlo",
    "Ubuntu Mono",
    "Noto Sans Mono",
    "Liberation Mono",
    "Droid Sans Mono",
    "Courier New",
    // 4) Platform emoji faces at the very tail so emoji (`ℹ️`, `🚀`) do not hit random symbol fonts
    "Segoe UI Emoji",
    "Apple Color Emoji",
    "Noto Color Emoji",
];

static BUNDLED_FONTS_REGISTERED: OnceLock<()> = OnceLock::new();
static RESOLVED_MONO_STACK: OnceLock<(SharedString, FontFallbacks)> = OnceLock::new();

/// Registers the bundled 4-style `DejaVu Sans Mono` font family into GPUI's `TextSystem`.
/// Safe and idempotent across multiple windows or tests.
pub fn register_bundled_terminal_fonts(cx: &App) {
    BUNDLED_FONTS_REGISTERED.get_or_init(|| {
        let faces: Vec<Cow<'static, [u8]>> = vec![
            Cow::Borrowed(DEJAVU_MONO_REGULAR),
            Cow::Borrowed(DEJAVU_MONO_BOLD),
            Cow::Borrowed(DEJAVU_MONO_OBLIQUE),
            Cow::Borrowed(DEJAVU_MONO_BOLD_OBLIQUE),
            Cow::Borrowed(ROBOTO_MONO_NERD_FONT),
        ];
        if let Err(err) = cx.text_system().add_fonts(faces) {
            eprintln!("Failed to register bundled DejaVu Sans Mono fonts: {err:#}");
        }
    });
}

/// Mechanism 4: Returns OpenType `FontFeatures` for terminal shaping.
/// When `font_ligatures == false`, explicitly disables `liga`, `clig`, and `calt`
/// so multi-character sequences (`->`, `!=`, `--`, `fi`) never merge across columns.
#[must_use]
pub fn terminal_font_features(font_ligatures: bool) -> FontFeatures {
    if font_ligatures {
        FontFeatures::default()
    } else {
        static DISABLED: std::sync::OnceLock<FontFeatures> = std::sync::OnceLock::new();
        DISABLED
            .get_or_init(|| {
                FontFeatures(Arc::new(
                    ["liga", "clig", "calt"]
                        .map(|tag| (tag.to_owned(), 0))
                        .into(),
                ))
            })
            .clone()
    }
}

/// Returns `true` if `family` is a known proportional CJK/UI/serif font that must NEVER
/// enter the terminal fallback list (unless zero CJK monospace fonts exist on the host).
#[must_use]
pub fn is_proportional_font_name(family: &str) -> bool {
    let lower = family.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    if lower.contains("emoji") {
        return false;
    }
    // Any CJK / Sans / Serif face lacking a fixed-width marker (`mono`, `term`, `code`, `hw`, `fixed`, `console`)
    let has_mono_marker = lower.contains("mono")
        || lower.contains("term")
        || lower.contains("code")
        || lower.contains("fixed")
        || lower.contains("console")
        || lower.contains("hw")
        || lower.contains("menlo")
        || lower.contains("consolas")
        || lower.contains("courier")
        || lower.contains("hack")
        || lower.contains("iosevka")
        || lower.contains("lilex")
        || lower.contains("meslo");
    !has_mono_marker
}

fn push_unique_fallback(fallbacks: &mut Vec<String>, primary: &str, candidate: &str) {
    let trimmed = candidate.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case(primary)
        || fallbacks.iter().any(|f| f.eq_ignore_ascii_case(trimmed))
    {
        return;
    }
    fallbacks.push(trimmed.to_owned());
}

/// Mechanism 2: Builds the curated non-proportional fallback list given `installed` system fonts.
/// Guarantees `BUNDLED_TERMINAL_FONT_FAMILY` precedes CJK/Emoji fallbacks and excludes
/// proportional CJK faces (`Noto Sans CJK SC`, `Noto Serif CJK SC`, `WenQuanYi Zen Hei`, etc.).
#[must_use]
pub fn build_terminal_fallback_list(installed: &[String], primary: &str) -> Vec<String> {
    let mut fb = Vec::with_capacity(16);

    // Always anchor bundled Latin monospace first (unless it is already `primary`)
    push_unique_fallback(&mut fb, primary, BUNDLED_TERMINAL_FONT_FAMILY);
    // Bundled Nerd Font follows so PUA icon code points resolve on hosts without
    // any Nerd Font installed.
    push_unique_fallback(&mut fb, primary, BUNDLED_NERD_FONT_FAMILY);

    for &cand in CURATED_MONOSPACE_FALLBACKS {
        if let Some(found) = installed.iter().find(|n| n.eq_ignore_ascii_case(cand)) {
            push_unique_fallback(&mut fb, primary, found);
        } else if cand.eq_ignore_ascii_case(BUNDLED_TERMINAL_FONT_FAMILY) {
            push_unique_fallback(&mut fb, primary, BUNDLED_TERMINAL_FONT_FAMILY);
        }
    }

    // Discover additional installed monospace / CJK-mono faces dynamically, strictly rejecting proportional faces
    for name in installed {
        if fb.len() >= 18 {
            break;
        }
        if !is_proportional_font_name(name) {
            push_unique_fallback(&mut fb, primary, name);
        }
    }

    // Last-resort emergency CJK recovery ONLY if zero CJK-capable faces were found above
    let has_any_cjk = primary.to_ascii_lowercase().contains("cjk")
        || primary.to_ascii_lowercase().contains("maple")
        || primary.to_ascii_lowercase().contains("sarasa")
        || fb.iter().any(|n| {
            let l = n.to_ascii_lowercase();
            l.contains("cjk")
                || l.contains("maple")
                || l.contains("sarasa")
                || l.contains("hei")
                || l.contains("droid sans fallback")
        });
    if !has_any_cjk {
        for emergency in [
            "Droid Sans Fallback",
            "Noto Sans CJK SC",
            "WenQuanYi Zen Hei",
        ] {
            if let Some(found) = installed.iter().find(|n| n.eq_ignore_ascii_case(emergency)) {
                push_unique_fallback(&mut fb, primary, found);
                break;
            }
        }
    }

    fb
}

/// Enumerates installed font families that are eligible terminal primaries: every
/// non-proportional face GPUI can shape, sorted case-insensitively and bounded so a
/// misbehaving host cannot produce an unbounded menu.
#[must_use]
pub fn enumerate_terminal_fonts(window: &Window) -> Vec<String> {
    let installed = window.text_system().all_font_names();
    let mut families: Vec<String> = installed
        .into_iter()
        .filter(|name| !is_proportional_font_name(name))
        // The bundled Nerd Font is a fallback face, not a terminal primary choice.
        .filter(|name| !name.trim().eq_ignore_ascii_case(BUNDLED_NERD_FONT_FAMILY))
        .map(|name| {
            // Prefer the display name; fall back to the raw family string.
            name.trim().to_owned()
        })
        .filter(|name| !name.is_empty())
        .collect();
    families.sort_by_key(|name| name.to_ascii_lowercase());
    families.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    families.truncate(200);
    families
}

/// Resolves the terminal font stack for an explicit choice. `None` (or a family that is not
/// installed) resolves the automatic stack, so a removed system font can never break the
/// terminal: it falls back to the bundled primary plus the curated fallback chain.
#[must_use]
pub fn resolve_terminal_font_stack(
    window: &Window,
    preferred: Option<&str>,
) -> (SharedString, FontFallbacks) {
    let preferred = preferred.map(str::trim).filter(|name| !name.is_empty());
    let Some(preferred) = preferred else {
        return resolve_monospace_font(window);
    };
    let installed = window.text_system().all_font_names();
    let exists = installed
        .iter()
        .any(|name| name.eq_ignore_ascii_case(preferred));
    if !exists {
        return resolve_monospace_font(window);
    }
    let fallback_list = build_terminal_fallback_list(&installed, preferred);
    let fallbacks = FontFallbacks::from_fonts(fallback_list);
    (SharedString::from(preferred.to_owned()), fallbacks)
}

/// Resolves the primary true-monospace font family and strict monospace fallback chain.
pub fn resolve_monospace_font(window: &Window) -> (SharedString, FontFallbacks) {
    RESOLVED_MONO_STACK
        .get_or_init(|| {
            let text_system = window.text_system();
            let installed = text_system.all_font_names();
            let features = terminal_font_features(false);

            let is_true_mono = |family: &str| -> bool {
                let font = Font {
                    family: SharedString::from(family.to_owned()),
                    features: features.clone(),
                    fallbacks: None,
                    weight: FontWeight::NORMAL,
                    style: FontStyle::Normal,
                };
                let run_i = TextRun {
                    len: 10,
                    font: font.clone(),
                    color: gpui::white(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let run_w = TextRun {
                    len: 10,
                    font,
                    color: gpui::white(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let wi = text_system
                    .shape_line(SharedString::from("iiiiiiiiii"), px(14.0), &[run_i], None)
                    .width;
                let ww = text_system
                    .shape_line(SharedString::from("WWWWWWWWWW"), px(14.0), &[run_w], None)
                    .width;
                wi > px(10.0) && (wi - ww).abs() < px(0.25)
            };

            let mut chosen: Option<String> = None;
            for &cand in PREFERRED_LATIN_MONO_FAMILIES {
                if let Some(found) = installed.iter().find(|n| n.eq_ignore_ascii_case(cand))
                    && is_true_mono(found)
                {
                    chosen = Some(found.clone());
                    break;
                }
            }
            if chosen.is_none() && is_true_mono(BUNDLED_TERMINAL_FONT_FAMILY) {
                chosen = Some(BUNDLED_TERMINAL_FONT_FAMILY.to_owned());
            }
            if chosen.is_none() {
                for name in &installed {
                    if !is_proportional_font_name(name) && is_true_mono(name) {
                        chosen = Some(name.clone());
                        break;
                    }
                }
            }

            let primary = chosen.unwrap_or_else(|| BUNDLED_TERMINAL_FONT_FAMILY.to_owned());
            let fb_list = build_terminal_fallback_list(&installed, &primary);
            (
                SharedString::from(primary),
                FontFallbacks::from_fonts(fb_list),
            )
        })
        .clone()
}

/// Complete measured cell & baseline metrics for a terminal viewport.
#[derive(Clone, Copy, Debug)]
pub struct CellMetrics {
    pub cell_w: Pixels,
    pub cell_h: Pixels,
    pub font_size: Pixels,
    pub cursor_h: Pixels,
    /// Effective visible ascent used to center ink while preserving a shared baseline.
    pub primary_ascent: Pixels,
    pub primary_descent: Pixels,
    pub scale_factor: f32,
}

impl CellMetrics {
    /// Conservative fallback metrics before a `Window` has performed its first frame measurement.
    #[must_use]
    pub fn fallback(font_size_px: f32) -> Self {
        let fs = font_size_px.max(8.0);
        let cell_h_f = (fs * 1.38).round().max(16.0);
        let base_cursor_h = (fs * 1.02).round().clamp(11.0, (cell_h_f - 5.0).max(11.0));
        // Blinking block cursor height increased by +2.0px (`+ 4.0` over `base_cursor_h`).
        let cursor_h_f = (base_cursor_h + 4.0).min((cell_h_f - 1.0).max(15.0));
        Self {
            cell_w: px(fs * 0.60),
            cell_h: px(cell_h_f),
            font_size: px(fs),
            cursor_h: px(cursor_h_f),
            primary_ascent: px(fs * 0.80),
            primary_descent: px(fs * 0.20),
            scale_factor: 1.0,
        }
    }
}

fn primary_font_vertical_metrics(
    text_system: &TextSystem,
    font_id: FontId,
    font_size: Pixels,
) -> (Pixels, Pixels) {
    let ascent = px((text_system.ascent(font_id, font_size) / px(1.0)).max(0.0));
    let descent = px((text_system.descent(font_id, font_size) / px(1.0)).abs());
    (ascent, descent)
}

/// Use capital height for the visible top of typical terminal text. Some fonts,
/// including DejaVu Sans Mono, do not publish this metric; estimate a typical
/// capital height from the em size, capped by the font's typographic ascent.
fn effective_visible_ascent(ascent: Pixels, cap_height: Pixels, font_size: Pixels) -> Pixels {
    if cap_height > px(0.0) && cap_height <= ascent {
        cap_height
    } else {
        (font_size * 0.70).min(ascent)
    }
}

/// Mechanism 3: Snaps terminal row height to an integer physical device pixel step (`scale_factor`)
/// so every row shares the exact same vertical subpixel phase.
#[must_use]
pub fn snap_line_height_to_device_pixel(line_height: Pixels, scale_factor: f32) -> Pixels {
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let lh = line_height / px(1.0);
    px(((lh * scale).round().max(1.0)) / scale)
}

/// Snaps a `Bounds<Pixels>` rectangle's corners to exact physical device pixels (`scale_factor`),
/// guaranteeing `snapped_right(col) == snapped_left(col + 1)` and `snapped_bottom(row) == snapped_top(row + 1)`.
#[must_use]
pub fn pixel_snap_bounds(bounds: Bounds<Pixels>, scale_factor: f32) -> Bounds<Pixels> {
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let snap = |v: Pixels| -> Pixels { px(((v / px(1.0)) * scale).round() / scale) };
    let x0 = snap(bounds.origin.x);
    let y0 = snap(bounds.origin.y);
    let x1 = snap(bounds.origin.x + bounds.size.width);
    let y1 = snap(bounds.origin.y + bounds.size.height);
    Bounds::from_corners(point(x0, y0), point(x1, y1))
}

/// Mechanism 3: Cancels GPUI's per-run `(layout_ascent - layout_descent) * 0.5` centering shift
/// so fallback CJK, Nerd Font, and symbol glyphs land on the exact same baseline as primary Latin runs.
#[must_use]
pub fn aligned_run_position_y(
    position_y: Pixels,
    primary_ascent: Pixels,
    primary_descent: Pixels,
    layout_ascent: Pixels,
    layout_descent: Pixels,
) -> Pixels {
    if primary_ascent + primary_descent <= px(0.0) {
        return position_y;
    }
    position_y + ((primary_ascent - primary_descent) - (layout_ascent - layout_descent)) * 0.5
}

/// Mechanism 1: Measures exact primary `'m'` advance + natural `(ascent + |descent|)` line height.
pub fn measure_terminal_cell_metrics(
    window: &Window,
    family: &SharedString,
    fallbacks: &Option<FontFallbacks>,
    font_size_px: f32,
    font_ligatures: bool,
) -> CellMetrics {
    let scale_factor = window.scale_factor();
    let text_system = window.text_system();
    let font_size = px(font_size_px);
    let primary_font = Font {
        family: family.clone(),
        features: terminal_font_features(font_ligatures),
        fallbacks: fallbacks.clone(),
        weight: FontWeight::NORMAL,
        style: FontStyle::Normal,
    };

    let font_id = text_system.resolve_font(&primary_font);
    let (font_ascent, primary_descent) =
        primary_font_vertical_metrics(text_system, font_id, font_size);
    // Font ascenders include reserved space above ordinary glyphs. Center a representative
    // capital-plus-descender ink box instead, but keep the same baseline for every run.
    let primary_ascent = effective_visible_ascent(
        font_ascent,
        text_system.cap_height(font_id, font_size),
        font_size,
    );

    // Exact unrounded `'m'` advance so primary glyphs match `glyph_pos * force_width` to 0.00px
    // without hitting `gpui-pre`'s `apply_force_width_to_layout` 1px threshold sawtooth.
    let cell_w = text_system
        .advance(font_id, font_size, 'm')
        .map(|adv| adv.width)
        .ok()
        .filter(|&w| w > px(2.0))
        .unwrap_or_else(|| {
            let probe_run = TextRun {
                len: 10,
                font: primary_font,
                color: gpui::white(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped_w = text_system
                .shape_line(
                    SharedString::from("mmmmmmmmmm"),
                    font_size,
                    &[probe_run],
                    None,
                )
                .width
                / 10.0;
            if shaped_w > px(2.0) {
                shaped_w
            } else {
                px((font_size_px * 0.60).max(6.0))
            }
        });

    let natural_h = (font_ascent + primary_descent) / px(1.0);
    let base_h = if natural_h > 4.0 {
        natural_h
    } else {
        font_size_px * 1.20
    };
    let raw_line_h = px((base_h * DEFAULT_TERMINAL_LINE_HEIGHT_MULTIPLIER).max(15.0));
    let cell_h = snap_line_height_to_device_pixel(raw_line_h, scale_factor);
    let cell_h_f = cell_h / px(1.0);

    let base_cursor_h = (font_size_px * 1.02)
        .round()
        .clamp(11.0, (cell_h_f - 5.0).max(11.0));
    // Blinking block cursor height increased by +2.0px (`+ 4.0` over `base_cursor_h`).
    let cursor_h_f = (base_cursor_h + 4.0).min((cell_h_f - 1.0).max(15.0));

    CellMetrics {
        cell_w,
        cell_h,
        font_size,
        cursor_h: px(cursor_h_f),
        primary_ascent,
        primary_descent,
        scale_factor,
    }
}

/// Segment produced by splitting a terminal style run into procedural cell drawings and
/// uniform-stride (`1 * cell_w` or `2 * cell_w`) text batches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StrideSegment {
    /// Procedural box-drawing / block / braille character(s) occupying `[col, col + span_cols)`.
    Procedural { col: u16, span_cols: u16, ch: char },
    /// Contiguous text cells sharing identical `cell_stride` (`1` or `2` columns per character),
    /// shaped in one `shape_line` call with `force_width = Some(cell_w * f32::from(cell_stride))`.
    Text {
        col: u16,
        byte_range: Range<usize>,
        cell_stride: u8,
        is_ascii: bool,
    },
}

/// `true` when `prev` is a lone regional indicator and `next` starts with one,
/// so the two one-column cells form a single flag grapheme (`🇺🇸`) that must
/// not be split across shaping runs.
fn completes_regional_indicator_pair(prev: &str, next: &str) -> bool {
    fn is_regional_indicator(c: char) -> bool {
        ('\u{1F1E6}'..='\u{1F1FF}').contains(&c)
    }
    let mut prev_chars = prev.chars();
    matches!(
        (prev_chars.next(), prev_chars.next(), next.chars().next()),
        (Some(a), None, Some(b)) if is_regional_indicator(a) && is_regional_indicator(b)
    )
}

/// Mechanism 1: Splits cells within `col_range` into coalesced procedural cell-drawing runs and
/// stride-homogeneous (`1-col` ASCII, `1-col` Unicode, `2-col` wide CJK) text batches.
#[must_use]
pub fn segment_run_by_stride(
    row_text: &str,
    cells: &[VtCellMetric],
    col_range: Range<u16>,
) -> Vec<StrideSegment> {
    let mut out: Vec<StrideSegment> = Vec::new();
    // Column just past the last text cell emitted into `out`, or `None` after a
    // gap or a procedural segment. Text runs only merge when the next cell starts
    // exactly here. Counting characters instead would overcount zero-width
    // characters (ZWJ, combining marks), which share the preceding cell.
    let mut text_end_col: Option<u16> = None;

    for cell in cells {
        if cell.col < col_range.start {
            continue;
        }
        if cell.col >= col_range.end {
            break;
        }
        if cell.is_wide_spacer || cell.width == 0 {
            continue;
        }
        let Some(cell_str) = row_text.get(cell.byte_range.clone()) else {
            continue;
        };
        let stride = cell.width.max(1);

        if let Some(proc_ch) = box_drawing::is_procedural_cell_glyph(cell_str) {
            text_end_col = None;
            // Coalesce horizontally adjacent identical box/block characters (`───`, `███`, `═══`)
            if box_drawing::is_horizontally_coalesceable(proc_ch)
                && let Some(StrideSegment::Procedural {
                    col: prev_col,
                    span_cols,
                    ch: prev_ch,
                }) = out.last_mut()
                && *prev_ch == proc_ch
                && *prev_col + *span_cols == cell.col
            {
                *span_cols += u16::from(stride);
                continue;
            }
            out.push(StrideSegment::Procedural {
                col: cell.col,
                span_cols: u16::from(stride),
                ch: proc_ch,
            });
            continue;
        }

        let is_ascii = cell_str.is_ascii() && stride == 1;
        // Merge contiguous cells with identical `(cell_stride, is_ascii)` and contiguous byte range
        // so ASCII batches (`stride = 1`), 2-col CJK batches (`stride = 2`), and 1-col symbol runs
        // each receive an exact `Some(cell_w * stride)` in `shape_line`.
        if let Some(StrideSegment::Text {
            byte_range: prev_bytes,
            cell_stride: prev_stride,
            is_ascii: prev_ascii,
            ..
        }) = out.last_mut()
            && *prev_stride == stride
            && *prev_ascii == is_ascii
            && prev_bytes.end == cell.byte_range.start
            && text_end_col == Some(cell.col)
            && (is_ascii
                || stride == 2
                || completes_regional_indicator_pair(
                    row_text.get(prev_bytes.clone()).unwrap_or_default(),
                    cell_str,
                ))
        {
            prev_bytes.end = cell.byte_range.end;
            text_end_col = Some(cell.col + u16::from(stride));
            continue;
        }

        if cell_str.trim().is_empty() {
            text_end_col = None;
        } else {
            out.push(StrideSegment::Text {
                col: cell.col,
                byte_range: cell.byte_range.clone(),
                cell_stride: stride,
                is_ascii,
            });
            text_end_col = Some(cell.col + u16::from(stride));
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_theme::TerminalScheme;
    use term_vt::{TerminalEmulator, TerminalGridSize};

    #[test]
    fn disabling_terminal_ligatures_disables_liga_clig_and_calt() {
        let off = terminal_font_features(false);
        for tag in ["liga", "clig", "calt"] {
            assert!(
                off.tag_value_list()
                    .iter()
                    .any(|(name, val)| name == tag && *val == 0),
                "{tag} must be disabled when font_ligatures == false"
            );
        }
        let on = terminal_font_features(true);
        assert!(on.tag_value_list().is_empty());
    }

    #[test]
    fn bundled_nerd_font_is_not_offered_as_a_terminal_primary() {
        // The bundled Nerd Font is registered as a fallback; it has only one Regular
        // face, so it is not offered as a terminal primary.
        let fb = build_terminal_fallback_list(&[], BUNDLED_TERMINAL_FONT_FAMILY);
        assert!(
            !fb.iter().any(|f| f == BUNDLED_TERMINAL_FONT_FAMILY),
            "primary must not repeat in its own fallbacks: {fb:?}"
        );
        assert!(fb.iter().any(|f| f == BUNDLED_NERD_FONT_FAMILY));
        // When the bundled Nerd Font itself is the primary, it must not repeat as a fallback.
        let fb = build_terminal_fallback_list(&[], BUNDLED_NERD_FONT_FAMILY);
        assert!(!fb.iter().any(|f| f == BUNDLED_NERD_FONT_FAMILY));
    }

    #[test]
    fn bundled_nerd_face_embeds_icon_glyphs() {
        // Claude (cod_claude U+EC82), Octicons diff (U+F440), Font Awesome folder,
        // bookmark and database: the cc-band-pro icons and their neighbours.
        for cp in [0xEC82_u32, 0xF440, 0xF07B, 0xF02E, 0xF1C0, 0xE0B0, 0xE0B6] {
            assert!(
                ttf_has_codepoint(ROBOTO_MONO_NERD_FONT, cp),
                "bundled RobotoMono Nerd Font Mono lacks U+{cp:04X}"
            );
        }
    }

    /// Minimal cmap lookup (format 4 and 12 subtables) so the bundled Nerd Font's
    /// icon coverage is tested without a shaping dependency.
    fn ttf_has_codepoint(data: &[u8], cp: u32) -> bool {
        let be_u16 = |at: usize| u16::from_be_bytes([data[at], data[at + 1]]);
        let be_u32 = |at: usize| u32::from_be_bytes(data[at..at + 4].try_into().unwrap());
        let num_tables = usize::from(be_u16(4));
        let mut cmap = None;
        for i in 0..num_tables {
            let rec = 12 + 16 * i;
            if &data[rec..rec + 4] == b"cmap" {
                cmap = Some(usize::try_from(be_u32(rec + 8)).unwrap());
                break;
            }
        }
        let Some(cmap) = cmap else {
            return false;
        };
        let subtables = usize::from(be_u16(cmap + 2));
        for i in 0..subtables {
            let rec = cmap + 4 + 8 * i;
            let sub = cmap + usize::try_from(be_u32(rec + 4)).unwrap();
            match be_u16(sub) {
                12 => {
                    let groups = usize::try_from(be_u32(sub + 12)).unwrap();
                    for g in 0..groups {
                        let group = sub + 16 + 12 * g;
                        let (start, end, glyph) =
                            (be_u32(group), be_u32(group + 4), be_u32(group + 8));
                        if start <= cp && cp <= end && glyph != 0 {
                            return true;
                        }
                    }
                }
                4 => {
                    let segs = usize::from(be_u16(sub + 6)) / 2;
                    let ends = sub + 14;
                    let starts = ends + 2 * segs;
                    let deltas = starts + 2 * segs;
                    let offsets = deltas + 2 * segs;
                    for k in 0..segs {
                        let (start, end) = (
                            u32::from(be_u16(starts + 2 * k)),
                            u32::from(be_u16(ends + 2 * k)),
                        );
                        if !(start..=end).contains(&cp) {
                            continue;
                        }
                        let delta =
                            i16::from_be_bytes([data[deltas + 2 * k], data[deltas + 2 * k + 1]]);
                        let range_offset = be_u16(offsets + 2 * k);
                        let glyph = if range_offset == 0 {
                            (cp as i32 + i32::from(delta)) as u16
                        } else {
                            let at = offsets
                                + 2 * k
                                + usize::from(range_offset)
                                + 2 * (cp - start) as usize;
                            let gid = be_u16(at);
                            if gid == 0 {
                                0
                            } else {
                                (i32::from(gid) + i32::from(delta)) as u16
                            }
                        };
                        if glyph != 0 {
                            return true;
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }

    #[test]
    fn fallback_list_anchors_bundled_mono_first_and_rejects_proportional_cjk() {
        let installed = vec![
            "Noto Sans CJK SC".to_owned(),
            "Noto Serif CJK SC".to_owned(),
            "WenQuanYi Zen Hei".to_owned(),
            "DejaVu Sans".to_owned(),
            "Noto Sans Mono CJK SC".to_owned(),
            "JetBrains Mono".to_owned(),
            "Noto Color Emoji".to_owned(),
        ];
        let fb = build_terminal_fallback_list(&installed, "JetBrains Mono");
        assert_eq!(
            fb.first().map(String::as_str),
            Some(BUNDLED_TERMINAL_FONT_FAMILY)
        );
        // Bundled Nerd Font symbols sit right behind the bundled Latin mono so
        // icon code points render on hosts without any Nerd Font installed.
        assert_eq!(
            fb.get(1).map(String::as_str),
            Some(BUNDLED_NERD_FONT_FAMILY)
        );
        assert!(fb.iter().any(|f| f == "Noto Sans Mono CJK SC"));
        assert!(fb.iter().any(|f| f == "Noto Color Emoji"));
        // Proportional faces MUST NOT pollute the fallback stack when CJK-mono is available
        for forbidden in [
            "Noto Sans CJK SC",
            "Noto Serif CJK SC",
            "WenQuanYi Zen Hei",
            "DejaVu Sans",
        ] {
            assert!(
                !fb.iter().any(|f| f == forbidden),
                "proportional font {forbidden} leaked into terminal fallbacks: {fb:?}"
            );
        }
    }

    #[test]
    fn visible_cap_and_descender_box_is_centered_on_shared_baseline() {
        let row_y = px(40.0);
        let line_h = px(24.0);
        let visible_ascent = effective_visible_ascent(px(15.0), px(10.0), px(16.0));
        let descent = px(3.0);
        for (run_ascent, run_descent) in [(px(15.0), px(3.0)), (px(18.0), px(5.0))] {
            let y = aligned_run_position_y(row_y, visible_ascent, descent, run_ascent, run_descent);
            let baseline = y + (line_h + run_ascent - run_descent) * 0.5;
            let top_margin = baseline - visible_ascent - row_y;
            let bottom_margin = row_y + line_h - (baseline + descent);
            assert!(((top_margin - bottom_margin) / px(1.0)).abs() < 1e-5);
        }
        assert_eq!(
            effective_visible_ascent(px(15.0), px(0.0), px(20.0)),
            px(14.0)
        );
        assert_eq!(
            effective_visible_ascent(px(15.0), px(20.0), px(30.0)),
            px(15.0)
        );
    }

    #[test]
    fn aligned_run_position_y_cancels_fallback_font_baseline_shift() {
        let row_y = px(40.0);
        let line_h = px(20.0);
        let prim_asc = px(13.0);
        let prim_desc = px(3.0);
        // Suppose a CJK fallback font has ascent=16, descent=4 (shifted center!)
        let fb_asc = px(16.0);
        let fb_desc = px(4.0);

        let adjusted_y = aligned_run_position_y(row_y, prim_asc, prim_desc, fb_asc, fb_desc);
        // GPUI paints baseline at `origin_y + (line_h + ascent - descent) * 0.5`
        let primary_baseline = row_y + (line_h + prim_asc - prim_desc) * 0.5;
        let fallback_baseline = adjusted_y + (line_h + fb_asc - fb_desc) * 0.5;
        assert!(((primary_baseline - fallback_baseline) / px(1.0)).abs() < 1e-5);
    }

    #[test]
    fn line_height_and_bounds_snap_cleanly_across_scale_factors() {
        assert_eq!(snap_line_height_to_device_pixel(px(16.632), 1.0), px(17.0));
        assert_eq!(snap_line_height_to_device_pixel(px(16.632), 2.0), px(16.5));

        // Adjacent fractional-width cells (`cell_w = 8.42`) share zero-gap device-pixel edges
        let cw = 8.42_f32;
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            for col in 0..20 {
                let b0 = pixel_snap_bounds(
                    Bounds::new(
                        point(px(cw * col as f32), px(0.0)),
                        gpui::size(px(cw), px(19.0)),
                    ),
                    scale,
                );
                let b1 = pixel_snap_bounds(
                    Bounds::new(
                        point(px(cw * (col + 1) as f32), px(0.0)),
                        gpui::size(px(cw), px(19.0)),
                    ),
                    scale,
                );
                assert!(
                    ((b0.origin.x + b0.size.width - b1.origin.x) / px(1.0)).abs() < 1e-5,
                    "seam at col={col}, scale={scale}"
                );
            }
        }
    }

    #[test]
    fn emoji_and_combining_sequences_remain_whole_during_stride_segmentation() {
        let mut emu = TerminalEmulator::new(
            TerminalGridSize {
                cols: 50,
                rows: 2,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            TerminalScheme::dark(),
            64,
        )
        .unwrap();
        emu.feed_bytes("e\u{301} 👩\u{200d}💻 🇺🇸 🚀".as_bytes());
        let snap = emu.snapshot(true).unwrap();
        let row = &snap.rows[0];
        let segments = segment_run_by_stride(&row.text, &row.cells, 0..50);
        let rendered: String = segments
            .iter()
            .filter_map(|s| match s {
                StrideSegment::Text { byte_range, .. } => Some(&row.text[byte_range.clone()]),
                _ => None,
            })
            .collect();
        for grapheme in ["e\u{301}", "👩\u{200d}💻", "🇺🇸", "🚀"] {
            assert!(segments.iter().any(|s| matches!(s, StrideSegment::Text { byte_range, .. } if &row.text[byte_range.clone()] == grapheme)), "split grapheme: {grapheme:?}");
        }
        assert!(rendered.contains("e\u{301}"));
        assert!(rendered.contains("👩\u{200d}💻"));
        assert!(rendered.contains("🇺🇸"));
        assert!(rendered.contains("🚀"));
    }

    #[test]
    fn segment_run_by_stride_coalesces_box_lines_and_batches_ascii_and_cjk_separately() {
        let grid = TerminalGridSize {
            cols: 30,
            rows: 4,
            cell_width_px: 8,
            cell_height_px: 18,
        };
        let mut emu =
            TerminalEmulator::new(grid, TerminalScheme::dark(), 32).expect("alacritty emulator");
        emu.feed_bytes("┌───⁴proc中文ok┐".as_bytes());
        let snap = emu.snapshot(true).expect("snapshot");
        let row = &snap.rows[0];
        let segs = segment_run_by_stride(&row.text, &row.cells, 0..16);

        // 0: `┌` (1 col procedural)
        assert_eq!(
            segs[0],
            StrideSegment::Procedural {
                col: 0,
                span_cols: 1,
                ch: '┌'
            }
        );
        // 1: `───` coalesced into a single 3-col procedural span!
        assert_eq!(
            segs[1],
            StrideSegment::Procedural {
                col: 1,
                span_cols: 3,
                ch: '─'
            }
        );
        // 2: `⁴` (1-col non-ASCII symbol at col 4)
        assert!(matches!(
            segs[2],
            StrideSegment::Text {
                col: 4,
                cell_stride: 1,
                is_ascii: false,
                ..
            }
        ));
        // 3: `proc` batched into one 1-col ASCII run at col 5
        if let StrideSegment::Text {
            col,
            ref byte_range,
            cell_stride,
            is_ascii,
        } = segs[3]
        {
            assert_eq!((col, cell_stride, is_ascii), (5, 1, true));
            assert_eq!(&row.text[byte_range.clone()], "proc");
        } else {
            panic!("expected ASCII batch for 'proc', got {:?}", segs[3]);
        }
        // 4: `中文` batched into one 2-col CJK run at col 9 (`stride = 2`, 4 columns total!)
        if let StrideSegment::Text {
            col,
            ref byte_range,
            cell_stride,
            is_ascii,
        } = segs[4]
        {
            assert_eq!((col, cell_stride, is_ascii), (9, 2, false));
            assert_eq!(&row.text[byte_range.clone()], "中文");
        } else {
            panic!("expected 2-col CJK batch for '中文', got {:?}", segs[4]);
        }
        // 5: `ok` batched at col 13 (`9 + 4 = 13`), followed by `┐` at col 15!
        assert!(matches!(
            segs[5],
            StrideSegment::Text {
                col: 13,
                cell_stride: 1,
                is_ascii: true,
                ..
            }
        ));
        assert_eq!(
            segs[6],
            StrideSegment::Procedural {
                col: 15,
                span_cols: 1,
                ch: '┐'
            }
        );
    }

    #[test]
    fn fallback_cursor_height_adds_two_extra_units_within_row_bounds() {
        let m = CellMetrics::fallback(13.5);
        // At 13.5px font (`cell_h = 19px`), cursor height is 18px (increased by +2px from 16px).
        assert_eq!(m.cell_h, px(19.0));
        assert_eq!(m.cursor_h, px(18.0));
    }
}
