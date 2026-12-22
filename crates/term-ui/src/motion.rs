//! Motion primitives for GPUI elements.
//!
//! Adapted from the design of [`gpui-motion`](https://github.com/tecwds/gpui-motion)
//! (non-intrusive animation wrappers, stable element IDs, shared-clock loops and
//! `reduce_motion` support) for MetroTerm's vendored `gpui-pre` runtime, which
//! does not depend on `gpui-component`.
//!
//! The library never takes over component state: callers keep their existing
//! element and wrap it with [`loop_motion`] or build a ready-made effect with
//! [`light_sweep_bar`].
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

use std::time::Duration;

use gpui::{
    Animation, AnimationElement, AnimationExt, Div, ElementId, Hsla, IntoElement, ParentElement,
    Styled, TimedTransformation, Transformation, div, point, px, svg,
};

/// Minimum loop period. GPUI divides elapsed time by the period, so a zero
/// duration would produce NaN phases.
pub const MIN_LOOP_PERIOD: Duration = Duration::from_millis(1);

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
