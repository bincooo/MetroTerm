//! Motion primitives for GPUI elements.
//!
//! Adapted from the design of [`gpui-motion`](https://github.com/tecwds/gpui-motion)
//! (non-intrusive animation wrappers, stable element IDs, shared-clock loops and
//! `reduce_motion` support) for MetroTerm's vendored `gpui-pre` runtime, which
//! does not depend on `gpui-component`.
//!
//! The library never takes over component state: callers keep their existing
//! element and wrap it with [`loop_motion`] or build a ready-made effect with
//! [`light_sweep_bar`] or [`shimmer_text`].
//!
//! Behavior notes:
//! - Loops use [`Animation::repeat_synced`], so every loop is phase-locked to
//!   the app-wide clock instead of running its own timer.
//! - GPUI's `AnimationElement` renders a static frame when
//!   `App::reduce_motion` is enabled; MetroTerm does not duplicate that check.
//! - Loop animations redraw the whole window on every frame while mounted, so
//!   never mount a perpetual loop in an idle UI: even a tiny 2px accent makes
//!   the terminal grid repaint at frame rate and spikes CPU. Prefer
//!   [`light_sweep_bar`], which paints once and animates its sprite in the
//!   scene without re-rendering the view.
//! - `id` must be stable and unique among siblings for the element's lifetime;
//!   never build it with `format!` from a value that changes every render.

use std::ops::Range;
use std::time::Duration;

use gpui::{
    Animation, AnimationElement, AnimationExt, Div, ElementId, HighlightStyle, Hsla, IntoElement,
    ParentElement, SharedString, Styled, StyledText, TimedTransformation, Transformation, div,
    point, px, svg,
};
use unicode_segmentation::UnicodeSegmentation;

/// Minimum loop period. GPUI divides elapsed time by the period, so a zero
/// duration would produce NaN phases.
pub const MIN_LOOP_PERIOD: Duration = Duration::from_millis(1);

/// One pass of the [`shimmer_text`] light, from left of the text to right of it.
const SHIMMER_PERIOD: Duration = Duration::from_millis(2000);
/// Redraw cap of [`shimmer_text`]; the agent working icon uses the same rate.
const SHIMMER_MAX_FPS: f32 = 30.0;
/// Half width of the [`shimmer_text`] light band, in graphemes.
const SHIMMER_HALF_WIDTH: f32 = 3.0;

/// Wrap an element in a looping animation phase-locked to the shared app clock.
///
/// `animator` receives the element and the loop phase in `[0, 1]` and returns
/// the styled element for that frame. The animation repeats forever while the
/// element stays mounted; unmount it to stop the redraws.
pub fn loop_motion<T, F>(
    element: T,
    id: impl Into<ElementId>,
    period: Duration,
    animator: F,
) -> AnimationElement<T>
where
    T: IntoElement + Styled + 'static,
    F: Fn(T, f32) -> T + 'static,
{
    element.with_animation(
        id,
        Animation::new(period.max(MIN_LOOP_PERIOD)).repeat_synced(),
        animator,
    )
}

/// Horizontal position of the band's left edge for `phase` in `[0, 1]`.
///
/// The band starts fully off the bar's left edge (`-band_width`) and travels
/// `travel` pixels to the right, so it re-enters from outside on every loop
/// instead of popping into view.
#[must_use]
pub fn sweep_left(phase: f32, band_width: f32, travel: f32) -> f32 {
    -band_width.max(1.0) + phase.clamp(0.0, 1.0) * travel.max(0.0)
}

/// Brighten a color toward white for shimmer highlights, preserving hue.
#[must_use]
pub fn lighten(color: Hsla, amount: f32) -> Hsla {
    Hsla {
        l: (color.l + amount.clamp(0.0, 1.0)).clamp(0.0, 1.0),
        ..color
    }
}

/// Build a horizontal bar whose base color shows a glowing band sweeping across.
///
/// The glow is brightest at the band centre and fades outward on both sides.
/// The returned bar has no position or size: the caller applies layout styles
/// (for example `.absolute().top_0().left_0().right_0().h(px(2.0))`). The bar
/// clips its content, so the band never paints outside it.
///
/// The glow band is rasterized once as a tinted SVG sprite and moved by GPUI's
/// scene-level [`TimedTransformation`]. Later animation frames present the
/// existing scene without re-rendering this view or the terminal grid, so the
/// sweep does not cause the idle CPU spike of a view-level loop animation.
///
/// The sprite starts fully off the left edge so the sweep enters smoothly, but
/// GPUI culls a sprite whose *initial* pose lies entirely outside the clip —
/// and a culled sprite never registers its animation. The SVG therefore adds a
/// transparent tail as wide as `travel`; it paints nothing but keeps the
/// initial bounds intersecting the bar.
///
/// `band_width` is the band's width in logical pixels and `travel` is how far
/// its left edge moves across the bar before restarting off-screen.
#[must_use]
pub fn light_sweep_bar(period: Duration, base: Hsla, band_width: f32, travel: f32) -> Div {
    let band_width = band_width.max(1.0);
    let travel = travel.max(0.0);
    // The gradient occupies the leading `band_width`; the rest is transparent
    // so the sprite's first pose still overlaps the bar and is not culled.
    let total_width = band_width + travel;
    let highlight = lighten(base, 0.5);
    let glow_svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{total_width}" height="2" viewBox="0 0 {total_width} 2"><defs><linearGradient id="sweep" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#fff" stop-opacity="0"/><stop offset="0.5" stop-color="#fff" stop-opacity="1"/><stop offset="1" stop-color="#fff" stop-opacity="0"/></linearGradient></defs><rect width="{band_width}" height="2" fill="url(#sweep)"/></svg>"##
    );
    let transformation = TimedTransformation::new(period.max(MIN_LOOP_PERIOD))
        .from(Transformation::default())
        .to(Transformation::translate(point(px(travel), px(0.0))))
        .with_max_fps(30.0);
    let band = svg()
        .data(glow_svg.as_bytes())
        .text_color(highlight)
        .with_timed_transformation(transformation)
        .absolute()
        .top_0()
        .bottom_0()
        .left(px(-band_width))
        .w(px(total_width));
    div().overflow_hidden().bg(base).child(band)
}

/// Highlighted byte ranges of one [`shimmer_text`] frame at `phase` in `[0, 1]`.
///
/// The band center moves linearly from left to right. Each grapheme inside it
/// gets `highlight` with an alpha that falls off as a raised cosine, which GPUI
/// blends over the inherited text color. At phase 0 and 1 the band is entirely
/// outside the text, so nothing is highlighted.
#[must_use]
pub fn shimmer_highlights(
    text: &str,
    phase: f32,
    highlight: Hsla,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let travel = text.graphemes(true).count() as f32 + 2.0 * SHIMMER_HALF_WIDTH;
    let center = phase.clamp(0.0, 1.0) * travel - SHIMMER_HALF_WIDTH;
    text.grapheme_indices(true)
        .enumerate()
        .filter_map(|(index, (start, grapheme))| {
            let distance = (index as f32 + 0.5 - center).abs();
            (distance < SHIMMER_HALF_WIDTH).then(|| {
                let angle = std::f32::consts::PI * distance / SHIMMER_HALF_WIDTH;
                let style = HighlightStyle {
                    color: Some(highlight.opacity(0.5 + 0.5 * angle.cos())),
                    ..HighlightStyle::default()
                };
                (start..start + grapheme.len(), style)
            })
        })
        .collect()
}

/// Text with a band of light flowing across it, for work that is in progress.
///
/// Glyphs outside the band keep the inherited text color; size, weight and
/// clipping also come from the parent. Only colors change between frames, so
/// the layout stays put. Under `reduce_motion` GPUI renders phase 0, which is
/// the plain text.
///
/// Like [`loop_motion`] this re-renders the current view while mounted (capped
/// at 30 fps), so mount it only while the work runs, never in an idle UI.
#[must_use]
pub fn shimmer_text(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    highlight: Hsla,
) -> AnimationElement<Div> {
    let text = text.into();
    div().with_animation(
        id,
        Animation::new(SHIMMER_PERIOD)
            .repeat_synced()
            .with_max_fps(SHIMMER_MAX_FPS),
        move |el, phase| {
            let highlights = shimmer_highlights(&text, phase, highlight);
            el.child(StyledText::new(text.clone()).with_highlights(highlights))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweep_left_enters_from_off_screen_and_travels_right() {
        // Start fully outside the bar so the band does not pop into view.
        assert_eq!(sweep_left(0.0, 96.0, 300.0), -96.0);
        assert_eq!(sweep_left(0.5, 96.0, 300.0), 54.0);
        assert_eq!(sweep_left(1.0, 96.0, 300.0), 204.0);
        // Out-of-range phases clamp instead of escaping the travel distance.
        assert_eq!(sweep_left(-3.0, 96.0, 300.0), -96.0);
        assert_eq!(sweep_left(7.0, 96.0, 300.0), 204.0);
        // A degenerate band still yields a monotonic sweep.
        assert!(sweep_left(0.0, 0.0, 100.0) < sweep_left(1.0, 0.0, 100.0));
    }

    #[test]
    fn loop_period_is_clamped_and_lighten_preserves_hue() {
        assert!(MIN_LOOP_PERIOD > Duration::ZERO);
        let base = Hsla {
            h: 0.12,
            s: 0.6,
            l: 0.6,
            a: 1.0,
        };
        let lit = lighten(base, 0.5);
        assert_eq!(lit.h, base.h);
        assert_eq!(lit.s, base.s);
        assert!((lit.l - 1.0).abs() < f32::EPSILON);
        assert_eq!(lighten(base, -1.0).l, base.l);
    }

    const LIGHT: Hsla = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.9,
        a: 1.0,
    };

    #[test]
    fn shimmer_is_plain_text_at_both_ends_of_a_pass() {
        // Phase 0 is also the static frame shown under `reduce_motion`.
        for text in ["", "Pi", "Claude Code", "代码助手 👩‍💻"] {
            assert!(shimmer_highlights(text, 0.0, LIGHT).is_empty(), "{text}");
            assert!(shimmer_highlights(text, 1.0, LIGHT).is_empty(), "{text}");
        }
    }

    #[test]
    fn shimmer_band_moves_right_over_whole_graphemes() {
        let text = "Claude 代码👩‍💻 e\u{301}";
        let boundaries: Vec<usize> = text
            .grapheme_indices(true)
            .map(|(start, _)| start)
            .chain([text.len()])
            .collect();
        for step in 0..=60 {
            let runs = shimmer_highlights(text, step as f32 / 60.0, LIGHT);
            assert!(
                runs.iter()
                    .all(|(range, _)| boundaries.contains(&range.start)
                        && boundaries.contains(&range.end))
            );
            assert!(runs.windows(2).all(|pair| pair[0].0.end <= pair[1].0.start));
            assert!(
                runs.iter()
                    .all(|(_, style)| style.color.is_some_and(|c| c.a > 0.0 && c.a <= 1.0))
            );
        }
        let brightest = |phase| {
            shimmer_highlights(text, phase, LIGHT)
                .into_iter()
                .max_by(|a, b| {
                    let alpha = |style: &HighlightStyle| style.color.map_or(0.0, |c| c.a);
                    alpha(&a.1).total_cmp(&alpha(&b.1))
                })
                .map(|(range, _)| range.start)
        };
        assert!(brightest(0.3) < brightest(0.5));
        assert!(brightest(0.5) < brightest(0.7));
    }

    #[test]
    fn light_sweep_bar_clips_the_band_and_keeps_the_base_color() {
        let base = Hsla {
            h: 0.1,
            s: 0.5,
            l: 0.5,
            a: 1.0,
        };
        let mut bar = light_sweep_bar(Duration::from_millis(2600), base, 96.0, 300.0);
        assert_eq!(bar.style().overflow.x, Some(gpui::Overflow::Hidden));
        assert_eq!(bar.style().overflow.y, Some(gpui::Overflow::Hidden));
        assert_eq!(bar.style().background, Some(base.into()));
    }
}
