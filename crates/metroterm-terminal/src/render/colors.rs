//! Theme-derived paint colours for the terminal renderer.
//!
//! Ported from tty7's `terminal/element.rs` (`to_hsla`, `resolve`, `dim_fg`,
//! `PaintColors`) with the inputs swapped from tty7's `Config`/presets to
//! `MetroTheme`. The palette is the theme's 16 ANSI colours expanded to the
//! xterm 256-colour cube, and the search washes mirror the ones the find bar
//! already paints.

use std::cell::Cell;

use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use gpui::{Hsla, Rgba};
use metroterm_theme::{ColorRgba, MetroTheme};

/// Opacity applied to SGR 2 (faint) text before the legibility rescue.
const DIM_OPACITY: f32 = 0.66;

/// WCAG AA text floor used to walk faint ink back toward its undimmed contrast.
const TEXT_FLOOR: f32 = 4.5;

/// Convert a theme token to GPUI's colour representation, preserving alpha.
pub use metroterm_ui::to_hsla;

fn rgb_of(c: ColorRgba) -> Rgb {
    Rgb {
        r: c.r,
        g: c.g,
        b: c.b,
    }
}

fn color_rgba(c: Rgb) -> ColorRgba {
    ColorRgba {
        r: c.r,
        g: c.g,
        b: c.b,
        a: 0xFF,
    }
}

fn pack_rgb(c: Rgb) -> u32 {
    (c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32
}

fn unpack_rgb(n: u32) -> Rgb {
    Rgb {
        r: (n >> 16) as u8,
        g: (n >> 8) as u8,
        b: n as u8,
    }
}

fn hsla_to_rgb(c: Hsla) -> Rgb {
    let rgba = Rgba::from(c);
    Rgb {
        r: (rgba.r * 255.0).round().clamp(0.0, 255.0) as u8,
        g: (rgba.g * 255.0).round().clamp(0.0, 255.0) as u8,
        b: (rgba.b * 255.0).round().clamp(0.0, 255.0) as u8,
    }
}

/// Resolve an alacritty cell colour against the palette.
///
/// The boolean is `true` when the colour names the default foreground or
/// background, which callers use to decide whether to paint a cell background
/// at all.
#[must_use]
pub fn resolve(color: Color, palette: &[Rgb; 256], fg: Rgb, bg: Rgb) -> (Rgb, bool) {
    match color {
        Color::Spec(rgb) => (rgb, false),
        Color::Indexed(i) => (palette[i as usize], false),
        Color::Named(named) => match named {
            NamedColor::Foreground => (fg, true),
            NamedColor::Background => (bg, true),
            other => {
                let idx = other as usize;
                if idx < 256 {
                    (palette[idx], false)
                } else {
                    (fg, true)
                }
            }
        },
    }
}

/// SGR 2's colour: the ink at [`DIM_OPACITY`] over its cell, or — on a light
/// cell where that fade would be illegible — the opaque ink the contrast
/// bisection solves for. `legible` mirrors Settings → Appearance's palette
/// switch; off keeps the plain fade everywhere.
#[must_use]
pub fn dim_fg(fg: Hsla, under: Rgb, legible: bool) -> Hsla {
    let mut faded = fg;
    faded.a *= DIM_OPACITY;
    if !legible {
        return faded;
    }
    // A faint run is one (ink, background) pair repeated across the row, and
    // the rescue is a contrast bisection — remember the last answer so a
    // screen of dim text costs one solve per colour change, not one per cell.
    thread_local! {
        static LAST: Cell<Option<(u32, u32, Option<u32>)>> = const { Cell::new(None) };
    }
    let (ink, bg) = (pack_rgb(hsla_to_rgb(fg)), pack_rgb(under));
    let solved = LAST.with(|last| match last.get() {
        Some((i, b, s)) if i == ink && b == bg => s,
        _ => {
            let s = legible_dim(ink, bg, DIM_OPACITY);
            last.set(Some((ink, bg, s)));
            s
        }
    });
    match solved {
        Some(c) => Hsla {
            a: fg.a,
            ..to_hsla(color_rgba(unpack_rgb(c)))
        },
        None => faded,
    }
}

/// The opaque ink faint text is painted in on a light cell when the plain fade
/// would drop under the text floor; `None` when the fade already reads.
fn legible_dim(ink: u32, bg: u32, opacity: f32) -> Option<u32> {
    if is_dark(bg) {
        return None;
    }
    let faded = mix(bg, ink, opacity);
    let floor = TEXT_FLOOR.min(contrast(ink, bg));
    if contrast(faded, bg) >= floor {
        return None;
    }
    Some(bisect_contrast(faded, ink, bg, floor))
}

fn bisect_contrast(from: u32, toward: u32, against: u32, target: f32) -> u32 {
    const STEPS: u32 = 12;
    let rising = contrast(toward, against) > contrast(from, against);
    if rising && contrast(toward, against) <= target {
        return toward;
    }
    if !rising && contrast(toward, against) >= target {
        return toward;
    }
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..STEPS {
        let m = 0.5 * (lo + hi);
        let reached = if rising {
            contrast(mix(from, toward, m), against) >= target
        } else {
            contrast(mix(from, toward, m), against) <= target
        };
        if reached {
            hi = m;
        } else {
            lo = m;
        }
    }
    mix(from, toward, hi)
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let (ar, ag, ab) = (a >> 16 & 0xff, a >> 8 & 0xff, a & 0xff);
    let (br, bg, bb) = (b >> 16 & 0xff, b >> 8 & 0xff, b & 0xff);
    let ch = |x: u32, y: u32| (x as f32 + (y as f32 - x as f32) * t).round() as u32;
    (ch(ar, br) << 16) | (ch(ag, bg) << 8) | ch(ab, bb)
}

fn relative_luminance(c: u32) -> f32 {
    fn chan(v: u32) -> f32 {
        let s = v as f32 / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * chan(c >> 16 & 0xff) + 0.7152 * chan(c >> 8 & 0xff) + 0.0722 * chan(c & 0xff)
}

fn contrast(a: u32, b: u32) -> f32 {
    let (l1, l2) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

fn is_dark(bg: u32) -> bool {
    relative_luminance(bg) < 0.5
}

/// Everything the cell grid and painter need to turn alacritty cells into
/// theme-faithful colours.
#[derive(Clone, Copy, Debug)]
pub struct PaintColors {
    pub default_fg: Hsla,
    pub default_bg: Hsla,
    pub caret: Hsla,
    pub selection_bg: Hsla,
    /// Other occurrences of the selected text, painted beneath the selection.
    pub selection_match_bg: Hsla,
    pub match_bg: Hsla,
    pub current_match_bg: Hsla,
    pub fg_rgb: Rgb,
    pub bg_rgb: Rgb,
    pub legible_dim: bool,
    pub palette: [Rgb; 256],
}

impl PaintColors {
    /// Build the render palette from a [`MetroTheme`].
    #[must_use]
    pub fn from_theme(theme: &MetroTheme) -> Self {
        let fg_rgb = rgb_of(theme.terminal.foreground);
        let bg_rgb = rgb_of(theme.terminal.background);
        Self {
            default_fg: to_hsla(theme.terminal.foreground),
            default_bg: to_hsla(theme.terminal.background),
            caret: to_hsla(theme.terminal.cursor),
            selection_bg: to_hsla(theme.terminal.selection_bg),
            selection_match_bg: to_hsla(theme.ui.find_other_bg),
            // Match the find bar: plain hits use the softer wash, the active
            // hit uses the stronger one.
            match_bg: to_hsla(theme.ui.find_other_bg),
            current_match_bg: to_hsla(theme.ui.find_current_bg),
            fg_rgb,
            bg_rgb,
            legible_dim: true,
            palette: theme.terminal.palette_256().map(rgb_of),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
    use gpui::{Hsla, Rgba};
    use metroterm_theme::{ColorRgba, MetroTheme, MetroThemeMode, TerminalScheme};

    fn rgb_of(c: ColorRgba) -> Rgb {
        Rgb {
            r: c.r,
            g: c.g,
            b: c.b,
        }
    }

    fn rgb_bytes(c: ColorRgba) -> (u8, u8, u8, u8) {
        (c.r, c.g, c.b, c.a)
    }

    fn hsla_bytes(c: Hsla) -> (u8, u8, u8, u8) {
        let rgba = Rgba::from(c);
        let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        (byte(rgba.r), byte(rgba.g), byte(rgba.b), byte(rgba.a))
    }

    fn linear(v: f32) -> f32 {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }

    fn luminance(c: [f32; 3]) -> f32 {
        0.2126 * linear(c[0]) + 0.7152 * linear(c[1]) + 0.0722 * linear(c[2])
    }

    fn contrast(a: [f32; 3], b: [f32; 3]) -> f32 {
        let (l1, l2) = (luminance(a), luminance(b));
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Contrast of `fg` as it actually composites over `under`, which is what a
    /// dimmed (translucent) run paints.
    fn composite_contrast(fg: Hsla, under: Rgb) -> f32 {
        let fg = Rgba::from(fg);
        let bg = [
            f32::from(under.r) / 255.0,
            f32::from(under.g) / 255.0,
            f32::from(under.b) / 255.0,
        ];
        let out = [
            fg.r * fg.a + bg[0] * (1.0 - fg.a),
            fg.g * fg.a + bg[1] * (1.0 - fg.a),
            fg.b * fg.a + bg[2] * (1.0 - fg.a),
        ];
        contrast(out, bg)
    }

    #[test]
    fn paint_colors_follow_each_metro_theme() {
        for mode in MetroThemeMode::ALL {
            let theme = MetroTheme::for_mode(mode);
            let colors = PaintColors::from_theme(&theme);

            assert_eq!(
                hsla_bytes(colors.default_bg),
                rgb_bytes(theme.terminal.background),
                "{mode:?} default_bg"
            );
            assert_eq!(
                hsla_bytes(colors.default_fg),
                rgb_bytes(theme.terminal.foreground),
                "{mode:?} default_fg"
            );
            assert_eq!(
                hsla_bytes(colors.caret),
                rgb_bytes(theme.terminal.cursor),
                "{mode:?} caret"
            );
            assert_eq!(
                hsla_bytes(colors.selection_bg),
                rgb_bytes(theme.terminal.selection_bg),
                "{mode:?} selection_bg"
            );
            assert_eq!(
                hsla_bytes(colors.selection_match_bg),
                rgb_bytes(theme.ui.find_other_bg),
                "{mode:?} selection_match_bg"
            );
            assert_eq!(
                hsla_bytes(colors.match_bg),
                rgb_bytes(theme.ui.find_other_bg),
                "{mode:?} match_bg"
            );
            assert_eq!(
                hsla_bytes(colors.current_match_bg),
                rgb_bytes(theme.ui.find_current_bg),
                "{mode:?} current_match_bg"
            );
            assert_eq!(colors.fg_rgb, rgb_of(theme.terminal.foreground));
            assert_eq!(colors.bg_rgb, rgb_of(theme.terminal.background));
            assert!(colors.legible_dim);
        }
    }

    #[test]
    fn palette_starts_with_ansi_and_expands_xterm_256() {
        for mode in MetroThemeMode::ALL {
            let theme = MetroTheme::for_mode(mode);
            let colors = PaintColors::from_theme(&theme);

            for (got, ansi) in colors.palette.iter().zip(theme.terminal.ansi.iter()) {
                assert_eq!(*got, rgb_of(*ansi), "{mode:?} ANSI entry");
            }

            let expected = theme.terminal.palette_256();
            for (i, (got, want)) in colors
                .palette
                .iter()
                .zip(expected.iter())
                .enumerate()
                .skip(16)
            {
                assert_eq!(*got, rgb_of(*want), "{mode:?} palette[{i}]");
            }

            // Spot-check the xterm colour cube and grayscale ramp directly.
            assert_eq!(colors.palette[16], Rgb { r: 0, g: 0, b: 0 });
            assert_eq!(colors.palette[196], Rgb { r: 255, g: 0, b: 0 });
            assert_eq!(
                colors.palette[231],
                Rgb {
                    r: 255,
                    g: 255,
                    b: 255,
                }
            );
            assert_eq!(colors.palette[232], Rgb { r: 8, g: 8, b: 8 });
            assert_eq!(
                colors.palette[255],
                Rgb {
                    r: 238,
                    g: 238,
                    b: 238,
                }
            );
        }
    }

    #[test]
    fn dim_fg_stays_readable_on_dark_and_light_cells() {
        for mode in MetroThemeMode::ALL {
            let theme = MetroTheme::for_mode(mode);
            let colors = PaintColors::from_theme(&theme);
            let dim = dim_fg(colors.default_fg, colors.bg_rgb, colors.legible_dim);
            let ratio = composite_contrast(dim, colors.bg_rgb);
            assert!(ratio >= 4.5, "{mode:?} dim fg contrast {ratio}");
        }
    }

    #[test]
    fn legible_dim_restores_low_contrast_ink_on_light_cells() {
        let light = MetroTheme::for_mode(MetroThemeMode::Light);
        let colors = PaintColors::from_theme(&light);
        let ink = to_hsla(ColorRgba::rgb(0x999999));

        let dim = dim_fg(ink, colors.bg_rgb, true);
        let ratio = composite_contrast(dim, colors.bg_rgb);
        let ink_ratio = composite_contrast(ink, colors.bg_rgb);

        assert!(
            ratio >= ink_ratio - 0.01,
            "rescued contrast {ratio} should reach the ink's {ink_ratio}"
        );
        assert!(
            (Rgba::from(dim).a - 1.0).abs() < 1e-4,
            "a rescued faint run must be opaque"
        );
    }

    #[test]
    fn non_legible_dim_keeps_the_plain_fade() {
        let light = MetroTheme::for_mode(MetroThemeMode::Light);
        let colors = PaintColors::from_theme(&light);
        let ink = to_hsla(ColorRgba::rgb(0x999999));

        let dim = dim_fg(ink, colors.bg_rgb, false);
        assert!((Rgba::from(dim).a - 0.66).abs() < 1e-4);
    }

    #[test]
    fn resolve_maps_spec_indexed_and_named_colors() {
        let palette = TerminalScheme::dark().palette_256().map(rgb_of);
        let fg = Rgb { r: 1, g: 2, b: 3 };
        let bg = Rgb { r: 4, g: 5, b: 6 };
        let spec = Rgb { r: 7, g: 8, b: 9 };

        assert_eq!(resolve(Color::Spec(spec), &palette, fg, bg), (spec, false));
        assert_eq!(
            resolve(Color::Indexed(196), &palette, fg, bg),
            (palette[196], false)
        );
        assert_eq!(
            resolve(Color::Named(NamedColor::Foreground), &palette, fg, bg),
            (fg, true)
        );
        assert_eq!(
            resolve(Color::Named(NamedColor::Background), &palette, fg, bg),
            (bg, true)
        );
        assert_eq!(
            resolve(Color::Named(NamedColor::Red), &palette, fg, bg),
            (palette[1], false)
        );
    }
}
