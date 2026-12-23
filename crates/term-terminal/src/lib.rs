//! GPUI Terminal View & custom `Element` canvas backed by `alacritty_terminal` (`term-vt`).
//!
//! Features:
//! - Auto-detected system monospace font + CJK/Unicode `FontFallbacks` with exact measured `cell_w`
//! - Cell-grid-locked rendering for both 1-col ASCII and 2-col wide CJK / symbol glyphs
//! - Blinking, lowered-height Metro cursor (`~74%` row height, solid during typing, hollow when unfocused)
//! - Pixel-aligned `[HH:MM:SS] + line_number` gutter sharing exact `cell_h` and `ShapedLine::paint` metrics
//! - Full SGR / X10 / UTF-8 / urxvt mouse click, drag, release & wheel forwarding (`top`, `htop`, `vim`, `tmux`)

pub(crate) mod box_drawing;
pub mod metrics;
pub mod render;

mod highlight;
mod history;
mod ime;
pub use term_util::path_drop;
mod prompt;
mod selection;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

type KeywordCache = HashMap<[u64; 2], (u64, MetroThemeMode, Arc<[VtStyleRun]>)>;

use alacritty_terminal::term::TermMode;
use gpui::{
    App, Bounds, ClipboardItem, Context, Element, ElementId, Entity, FocusHandle, Focusable, Font,
    FontFallbacks, FontStyle, FontWeight, GlobalElementId, InspectorElementId, InteractiveElement,
    IntoElement, KeyDownEvent, KeyUpEvent, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PaintQuad, ParentElement, Pixels, Point, Render, ScrollDelta, ScrollEvent,
    SharedString, StatefulInteractiveElement, Style, Styled, TextAlign, TextRun, Window, div, fill,
    point, prelude::FluentBuilder, px, relative, size,
};
use history::History;
use prompt::InputLine;
use term_core::{TerminalSessionHandle, TransportKind};
use term_i18n::i18n;
use term_theme::GutterMode;
use term_theme::{ColorRgba, MetroTheme, MetroThemeMode};
use term_vt::{
    ScrollCommand, TerminalSnapshot, VtCursorShape, VtKeyAction, VtKeyInput, VtLink, VtModifiers,
    VtMouseAction, VtMouseButton, VtMouseInput, VtSearchMatch, VtSearchState, VtStyleRun,
};

pub use metrics::{
    BUNDLED_NERD_FONT_FAMILY, BUNDLED_TERMINAL_FONT_FAMILY, CellMetrics,
    DEFAULT_TERMINAL_FONT_LIGATURES, aligned_run_position_y, build_terminal_fallback_list,
    enumerate_terminal_fonts, measure_terminal_cell_metrics, pixel_snap_bounds,
    register_bundled_terminal_fonts, resolve_monospace_font, resolve_terminal_font_stack,
    snap_line_height_to_device_pixel, terminal_font_features,
};
use term_ui::{
    FORM_CARET_HEIGHT, FORM_CARET_WIDTH, IconName, create_icon, render_form_text, to_hsla,
    with_metro_tooltip,
};

const CURSOR_BLINK_PERIOD_MS: u32 = 528;
const TERMINAL_PAD_X: f32 = 5.0;
const TERMINAL_PAD_Y: f32 = 4.0;
/// Extra breathing room below the last grid row so the terminal does not end
/// flush against the panel edge.
const TERMINAL_PAD_BOTTOM: f32 = 12.0;
const GUTTER_PAD_LEFT: f32 = 4.0;
const GUTTER_PAD_RIGHT: f32 = 4.0;

/// Metroterm has no Option-as-Alt preference yet: the legacy encoder always
/// treats Alt as meta (it prefixes the escape byte), so Option is Alt on macOS.
#[cfg(target_os = "macos")]
const MACOS_OPTION_AS_ALT: bool = true;

/// Computes the target scrollback row (`0..=total_rows - viewport_rows`) during scrollbar thumb drag.
#[must_use]
pub fn compute_scrollbar_drag_row(
    start_mouse_y: f32,
    current_mouse_y: f32,
    start_row: usize,
    viewport_h_px: f32,
    total_rows: usize,
    viewport_rows: usize,
) -> usize {
    let max_off = total_rows.saturating_sub(viewport_rows);
    if max_off == 0 {
        return 0;
    }
    let track_h = (viewport_h_px - 4.0).max(24.0);
    let ratio = (viewport_rows as f32) / (total_rows.max(1) as f32);
    let thumb_h = (track_h * ratio).clamp(24.0, track_h);
    let travel = (track_h - thumb_h).max(1.0);
    let dy = current_mouse_y - start_mouse_y;
    ((start_row as f32) + (dy / travel) * (max_off as f32))
        .round()
        .clamp(0.0, max_off as f32) as usize
}

/// The scrollbar thumb's top offset and height within a track `viewport_h_px`
/// tall, including the 2px inset at each end.
///
/// Returns `None` when every row fits and there is nothing to scroll. Shared by
/// the painter and the press hit-test so both use one geometry.
#[must_use]
pub fn scrollbar_thumb_geometry(
    viewport_h_px: f32,
    total_rows: usize,
    viewport_rows: usize,
    offset: usize,
) -> Option<(f32, f32)> {
    if total_rows <= viewport_rows {
        return None;
    }
    let track_h = (viewport_h_px - 4.0).max(24.0);
    let ratio = (viewport_rows as f32) / (total_rows.max(1) as f32);
    let thumb_h = (track_h * ratio).clamp(24.0, track_h);
    let max_off = total_rows.saturating_sub(viewport_rows);
    let frac = ((offset.min(max_off) as f32) / (max_off as f32)).clamp(0.0, 1.0);
    Some((2.0 + frac * (track_h - thumb_h), thumb_h))
}

/// Terminal gutter font size is strictly 1pt smaller than the active terminal font size.
#[must_use]
pub fn gutter_font_size_for(terminal_font_size_px: f32) -> f32 {
    (terminal_font_size_px - 1.0).max(8.0)
}

/// Where a wheel notch goes once the terminal's negotiated modes are known.
#[derive(Debug, PartialEq)]
pub enum WheelRoute {
    /// The application asked for mouse reporting; report button `base` (64 up, 65 down).
    Report { base: u8 },
    /// Alternate screen with alternate-scroll: send the arrow key the program expects.
    Arrows { seq: &'static [u8] },
    /// Nothing claimed the wheel: scroll metroterm's own scrollback.
    Scrollback,
}

/// Decide what a wheel notch means for `mode`, honouring Shift as the local override.
///
/// Mouse reporting wins over alternate-scroll because a TUI that enabled both
/// (`vim` on the alternate screen) wants the wheel event, not a cursor key.
#[must_use]
pub fn wheel_route(mode: TermMode, shift: bool, up: bool) -> WheelRoute {
    if !shift && mode.intersects(TermMode::MOUSE_MODE) {
        return WheelRoute::Report {
            base: if up { 64 } else { 65 },
        };
    }
    if !shift && mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
        let seq: &'static [u8] = match (up, mode.contains(TermMode::APP_CURSOR)) {
            (true, true) => b"\x1bOA",
            (true, false) => b"\x1b[A",
            (false, true) => b"\x1bOB",
            (false, false) => b"\x1b[B",
        };
        return WheelRoute::Arrows { seq };
    }
    WheelRoute::Scrollback
}

/// Whether a right-click belongs to metroterm's own menu rather than the terminal application.
///
/// While mouse reporting is active the unmodified click is the application's
/// alone; Shift is the escape hatch that reaches the host menu, matching how
/// Shift overrides mouse reporting for selection and the wheel. One click must
/// never feed both consumers.
#[must_use]
pub fn should_show_context_menu(mouse_mode: bool, shift: bool) -> bool {
    !mouse_mode || shift
}

/// Map GPUI's button enum to the reportable buttons; back/forward/other
/// buttons have no X10/SGR encoding here and are ignored.
fn vt_mouse_button(button: MouseButton) -> Option<VtMouseButton> {
    match button {
        MouseButton::Left => Some(VtMouseButton::Left),
        MouseButton::Middle => Some(VtMouseButton::Middle),
        MouseButton::Right => Some(VtMouseButton::Right),
        _ => None,
    }
}

/// Metrics for a frame: the measurement `render` resolved this frame, or the
/// conservative fallback before the first measurement.
///
/// The same `CellMetrics` feeds `TerminalGutterElement` and `render_frame`, so
/// both row coordinate systems share `cell_h`.
fn frame_metrics(last: Option<CellMetrics>, font_size_px: f32) -> CellMetrics {
    last.unwrap_or_else(|| CellMetrics::fallback(font_size_px))
}

/// Build one [`RowOverlay`] per viewport row from the snapshot.
///
/// Selection, search hits and keyword colouring are computed here rather than
/// in the painter so the renderer stays independent of the view's snapshot and
/// selection internals. Vectors are allocated only for rows that need them; a
/// missing column entry reads as `false`/`None` in [`render::cell::build_grid`].
///
/// These overlays (and the gutter) come from `self.snapshot` while the grid is
/// built from the live `Term`, so they can lag one frame behind the text.
/// Phase 3 moves selection onto the `Term` to close that gap.
#[allow(clippy::too_many_arguments)] // all inputs are distinct per-frame borrows
fn build_row_overlays(
    rows: usize,
    cols: usize,
    snapshot: &TerminalSnapshot,
    selection: Option<((u16, u16), (u16, u16))>,
    selection_matches: &[VtSearchMatch],
    search: &VtSearchState,
    find_open: bool,
    find_all: bool,
    find_query: &str,
    hovered_link: Option<&VtLink>,
    highlight_keywords: bool,
    keyword_runs: &[Arc<[VtStyleRun]>],
    mode: MetroThemeMode,
) -> Vec<render::cell::RowOverlay> {
    if rows == 0 || cols == 0 {
        return Vec::new();
    }
    let mut overlays = vec![render::cell::RowOverlay::default(); rows];

    if let Some(((ac, ar), (bc, br))) = selection {
        let ((c_start, r_start), (c_end, r_end)) = if (ar, ac) <= (br, bc) {
            ((ac, ar), (bc, br))
        } else {
            ((bc, br), (ac, ar))
        };
        let last_row = usize::from(r_end).min(rows - 1);
        for (r, overlay) in overlays
            .iter_mut()
            .enumerate()
            .take(last_row + 1)
            .skip(usize::from(r_start))
        {
            let c0 = if r == usize::from(r_start) {
                usize::from(c_start)
            } else {
                0
            };
            let c1 = if r == usize::from(r_end) {
                usize::from(c_end)
            } else {
                cols - 1
            };
            mark_columns(&mut overlay.selected, cols, c0, c1 + 1);
        }
    }

    // Other occurrences of the selected text, under the legacy condition: a
    // normal viewport selection with the find bar closed. They paint beneath
    // the selection itself.
    for hit in selection_matches {
        let Some(overlay) = overlays.get_mut(usize::from(hit.row)) else {
            continue;
        };
        mark_columns(
            &mut overlay.selection_match,
            cols,
            usize::from(hit.start_col),
            usize::from(hit.end_col),
        );
    }

    let searching = find_open && search.query.as_ref() == find_query;
    if searching {
        for hit in &search.active {
            if let Some(overlay) = overlays.get_mut(usize::from(hit.row)) {
                mark_columns(
                    &mut overlay.match_current,
                    cols,
                    usize::from(hit.start_col),
                    usize::from(hit.end_col),
                );
            }
        }
        if find_all {
            for hit in &search.visible {
                if let Some(overlay) = overlays.get_mut(usize::from(hit.row)) {
                    mark_columns(
                        &mut overlay.match_hit,
                        cols,
                        usize::from(hit.start_col),
                        usize::from(hit.end_col),
                    );
                }
            }
        }
    }

    if let Some(link) = hovered_link {
        for span in &link.spans {
            let Some(overlay) = overlays.get_mut(usize::from(span.row)) else {
                continue;
            };
            mark_columns(
                &mut overlay.link_hover,
                cols,
                usize::from(span.start_col),
                usize::from(span.end_col),
            );
        }
    }

    if highlight_keywords {
        for (r, row) in snapshot.rows.iter().take(rows).enumerate() {
            let fallback;
            let runs: &[VtStyleRun] = match keyword_runs.get(r) {
                Some(runs) => runs.as_ref(),
                None => {
                    fallback = highlight::colored_runs(row, mode);
                    &fallback
                }
            };
            let mut colors: Option<Vec<Option<gpui::Hsla>>> = None;
            let mut base_idx = 0usize;
            for run in runs {
                // `colored_runs` only changes a run's fg for keyword matches, so
                // a difference from the cell's base run identifies those cells.
                while base_idx + 1 < row.runs.len()
                    && row.runs[base_idx].col_range.end <= run.col_range.start
                {
                    base_idx += 1;
                }
                let base = row
                    .runs
                    .get(base_idx)
                    .filter(|base| base.col_range.contains(&run.col_range.start));
                if !base.is_some_and(|base| base.fg != run.fg) {
                    continue;
                }
                let colors = colors.get_or_insert_with(|| vec![None; cols]);
                for col in run.col_range.clone() {
                    if let Some(slot) = colors.get_mut(usize::from(col)) {
                        *slot = Some(to_hsla(run.fg));
                    }
                }
            }
            if let Some(colors) = colors {
                overlays[r].keyword_fg = colors;
            }
        }
    }

    overlays
}

/// Set `[start, end)` in a lazily-sized per-row flag vector.
fn mark_columns(flags: &mut Vec<bool>, cols: usize, start: usize, end: usize) {
    if start >= end {
        return;
    }
    let c0 = start.min(cols - 1);
    let c1 = (end - 1).min(cols - 1);
    if flags.len() < cols {
        flags.resize(cols, false);
    }
    flags[c0..=c1].fill(true);
}

/// Interactive GPUI entity wrapping a live `TerminalSessionHandle` (`alacritty_terminal` + PTY).
pub type WorkspaceKeyHandler =
    std::rc::Rc<dyn Fn(&gpui::Keystroke, &mut Window, &mut gpui::App) -> bool>;

pub type WorkspaceFocusHandler = std::rc::Rc<dyn Fn(&str, &mut gpui::App)>;
pub type WorkspaceContextHandler =
    std::rc::Rc<dyn Fn(&str, Point<Pixels>, &mut Window, &mut gpui::App)>;
pub type WorkspaceStatusHandler = std::rc::Rc<dyn Fn(&str, &mut gpui::App)>;

pub struct TerminalView {
    pub tab_id: String,
    element_id: SharedString,
    pub title: String,
    pub session: TerminalSessionHandle,
    pub focus_handle: FocusHandle,
    pub workspace_key_handler: Option<WorkspaceKeyHandler>,
    pub workspace_focus_handler: Option<WorkspaceFocusHandler>,
    pub workspace_context_handler: Option<WorkspaceContextHandler>,
    pub workspace_status_handler: Option<WorkspaceStatusHandler>,
    pub context_line: Option<String>,
    pub context_line_row: Option<u16>,
    pub context_line_frame: Option<Arc<TerminalSnapshot>>,
    pub theme: MetroTheme,
    pub font_family: SharedString,
    pub font_fallbacks: Option<FontFallbacks>,
    /// Explicit primary family chosen in preferences; `None` follows the automatic stack.
    pub font_family_override: Option<SharedString>,
    pub font_size_px: f32,
    pub font_ligatures: bool,
    /// Renders BOLD cell runs with the bold face; disabling falls back to regular weight.
    pub render_bold: bool,
    /// Explicit cursor shape from preferences; `None` follows the terminal (DECSCUSR).
    pub cursor_style_override: Option<VtCursorShape>,
    /// Whether the terminal cursor blinks; the find-field caret has its own behavior.
    pub cursor_blink_enabled: bool,
    /// Terminal-area background alpha (255 = opaque). Composites over the window background.
    pub background_alpha: u8,
    pub gutter_mode: GutterMode,
    pub snapshot: Arc<TerminalSnapshot>,
    pub selection_anchor: Option<(u16, u16)>,
    pub selection_head: Option<(u16, u16)>,
    /// The mouse selection in absolute scrollback coordinates:
    /// `(anchor_col, anchor_row, head_col, head_row)`, where a row is
    /// `snapshot.scrollbar.offset + viewport_row` (0 = oldest retained line).
    /// Unlike the viewport `selection_anchor`/`selection_head`, this survives
    /// scrolling, so a drag can auto-scroll while the selection keeps growing.
    selection_abs: Option<(u16, i32, u16, i32)>,
    /// Auto-scroll direction while a drag is past an edge: `-1` above the grid
    /// (toward history), `+1` below it (toward live output).
    drag_autoscroll: Option<i32>,
    drag_autoscroll_col: u16,
    drag_autoscroll_epoch: u64,
    /// Text of `selection_abs`, captured on release so painting and copy do not
    /// take the terminal lock every frame.
    selection_abs_text: Option<Arc<str>>,
    all_selection: Option<Arc<str>>,
    frozen_selection: Option<selection::FrozenSelection>,
    all_selection_epoch: u64,
    all_selection_pending: bool,
    pub picked_abs_line: Option<usize>,
    mouse_down_pos: Option<Point<Pixels>>,
    hovered_link: Option<VtLink>,
    link_hover_position: Option<Point<Pixels>>,
    pressed_link: Option<String>,
    is_selecting: bool,
    /// Button whose press this pane reported to the application, if any. A
    /// release or drag is only forwarded while it matches, so a button let go
    /// over another pane is not this program's to hear.
    mouse_grab: Option<MouseButton>,
    /// Last cell reported for drag/motion, to avoid flooding the PTY with
    /// reports for sub-cell pointer jitter.
    last_mouse_cell: Option<(u16, u16)>,
    pressed_terminal_keys: HashMap<String, VtKeyInput>,
    keyboard_focus_listener_installed: bool,
    sb_hovered: bool,
    sb_dragging: Option<(f32, usize, usize)>,
    /// Fractional rows left over from trackpad pixel deltas, so scrollback
    /// advances one row at a time instead of jumping.
    wheel_accum: f32,
    cursor_blink_on: bool,
    blink_elapsed_ms: u32,
    /// Shared caret blink phase for the find bar, advanced by the single 530ms
    /// global tick in the application shell. Deliberately independent of the
    /// terminal cursor's own 528ms blink pump and `cursor_blink_enabled`.
    find_caret_blink: term_ui::CaretBlink,
    /// Whether the find input (rather than the terminal grid) owns keyboard
    /// focus inside this view. Clicking the terminal grid clears it; blurring
    /// the whole view keeps it so refocusing restores the find field.
    find_focused: bool,
    /// Whether the find bar currently owns window focus in an active window,
    /// maintained by focus/blur and window-activation events. The global tick
    /// only advances the find caret while this holds, so an unfocused or
    /// inactive window never toggles or notifies.
    find_caret_active: bool,
    pub find_open: bool,
    pub find_query: String,
    find_cursor: usize,
    find_anchor: usize,
    find_dragging: bool,
    find_viewport: term_ui::TextViewport,
    ime_preedit: String,
    /// Terminal IME composition, painted at the cursor by the element. Kept
    /// separate from `ime_preedit`, which belongs to the find field.
    marked_text: String,
    pub find_all: bool,
    pub highlight_keywords: bool,
    keyword_cache: KeywordCache,
    image_cache: HashMap<u64, Arc<gpui::RenderImage>>,
    last_grid_dims: (u16, u16),
    last_bounds: Option<Bounds<Pixels>>,
    last_gutter_bounds: Option<Bounds<Pixels>>,
    last_cell_metrics: Option<CellMetrics>,
    /// Inputs the cached metrics were measured for: preferred font, size,
    /// ligatures and scale factor. Re-measuring every frame is wasteful (and
    /// an explicit font resolves the whole system font list).
    metrics_key: Option<(Option<SharedString>, f32, bool, f32)>,
    /// Last frame's cell grid, reused so a contended terminal lock can repaint
    /// it instead of waiting.
    pub(crate) grid_buf: Vec<render::cell::RenderCell>,
    /// Snapshot of the grid `grid_buf` was built from.
    pub(crate) grid_snap: Option<render::cell::GridSnapshot>,
    /// Local shell history seeded at startup and appended as commands are submitted.
    history: History,
    /// Whether inline ghost suggestions are drawn/accepted.
    ghost_enabled: bool,
    /// Input line read from the previous at-prompt frame.
    last_input_line: Option<InputLine>,
    /// Command observed leaving the prompt, awaiting its exit code on the next prompt.
    pending_cmd: Option<String>,
    /// Working directory captured when `pending_cmd` was submitted, recorded with
    /// it when the next prompt returns.
    pending_cwd: Option<String>,
    /// Snapshot revision at which the ghost suffix was last accepted. While it
    /// still matches `snapshot.revision` the shell has not echoed the accepted
    /// bytes yet, so a repeat accept and the drawn ghost are both suppressed.
    accepted_at_revision: Option<u64>,
}

/// One step of the prompt-transition state machine driven by `TerminalView::observe_prompt`.
#[derive(Debug, PartialEq, Eq)]
pub enum Capture {
    /// Left the prompt with this command text; remember it until the next prompt.
    SeedPending(String),
    /// Returned to the prompt; commit the pending command with its cwd/exit code.
    End,
    /// No prompt transition this frame.
    None,
}

/// Classify a prompt transition from the previous frame's `was_at_prompt` to `now_at_prompt`.
///
/// Leaving the prompt (a submit) seeds the pending command from the last input
/// line; returning to the prompt ends the command. Every other transition is a no-op.
pub fn capture_step(was_at_prompt: bool, now_at_prompt: bool, last_text: Option<&str>) -> Capture {
    match (was_at_prompt, now_at_prompt) {
        (true, false) => match last_text {
            Some(text) => Capture::SeedPending(text.to_owned()),
            None => Capture::None,
        },
        (false, true) => Capture::End,
        _ => Capture::None,
    }
}

/// Clip an absolute selection `(anchor_col, anchor_row, head_col, head_row)`
/// to a viewport starting at `offset` with `rows` × `cols`, returning the
/// visible inclusive endpoints. Rows are scrollback-relative
/// (`snapshot.scrollbar.offset + viewport_row`). `None` when the selection is
/// empty or entirely off-screen.
fn clip_abs_selection(
    selection: (u16, i32, u16, i32),
    offset: usize,
    rows: u16,
    cols: u16,
) -> Option<((u16, u16), (u16, u16))> {
    let (ac, ar, hc, hr) = selection;
    if (ac, ar) == (hc, hr) || rows == 0 || cols == 0 {
        return None;
    }
    let ((c0, r0), (c1, r1)) = if (ar, ac) <= (hr, hc) {
        ((ac, ar), (hc, hr))
    } else {
        ((hc, hr), (ac, ar))
    };
    let top = offset as i32;
    let bottom = top + i32::from(rows) - 1;
    if r1 < top || r0 > bottom {
        return None;
    }
    let first = r0.max(top);
    let last = r1.min(bottom);
    Some((
        (if first == r0 { c0 } else { 0 }, (first - top) as u16),
        (if last == r1 { c1 } else { cols - 1 }, (last - top) as u16),
    ))
}

/// Whether the `METROTERM_KEY_DEBUG` diagnostic log is enabled.
pub fn key_debug_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("METROTERM_KEY_DEBUG").is_some())
}

/// Hit-test a window position against the snapshot's links.
///
/// The position must lie inside the laid-out grid `bounds`; it is mapped to a
/// cell with the same metrics the painter uses. Kept pure so the mapping can be
/// tested without a live view or window.
#[must_use]
fn link_at_position(
    snapshot: &TerminalSnapshot,
    bounds: Bounds<Pixels>,
    metrics: CellMetrics,
    position: Point<Pixels>,
) -> Option<VtLink> {
    if !bounds.contains(&position) {
        return None;
    }
    let rel_x = (position.x - bounds.origin.x).max(px(0.0));
    let rel_y = (position.y - bounds.origin.y).max(px(0.0));
    let col = ((rel_x / metrics.cell_w).floor() as u16).min(snapshot.size.cols.saturating_sub(1));
    let row = ((rel_y / metrics.cell_h).floor() as u16).min(snapshot.size.rows.saturating_sub(1));
    snapshot.link_at(col, row)
}

impl TerminalView {
    pub fn new(
        tab_id: String,
        title: String,
        session: TerminalSessionHandle,
        theme: MetroTheme,
        font_size_px: f32,
        gutter_mode: GutterMode,
        cx: &mut Context<Self>,
    ) -> Self {
        register_bundled_terminal_fonts(cx);
        let focus_handle = cx.focus_handle();
        let snapshot = session.snapshot();
        let cols = snapshot.size.cols;
        let rows = snapshot.size.rows;

        // Background pump waking GPUI on dirty VT frames AND driving smooth 528ms cursor blinking.
        cx.spawn(async move |weak: gpui::WeakEntity<Self>, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep_going = weak
                    .update(cx, |this, cx| {
                        // `render` also applies frames; whichever path runs first
                        // wins and the other becomes a cheap revision compare.
                        let mut should_notify = this.sync_latest_snapshot();
                        // The find bar no longer rides this pump: its caret is
                        // driven by the single 530ms global tick, so only the
                        // terminal cursor blinks here.
                        if !should_notify && this.snapshot.cursor.visible {
                            this.blink_elapsed_ms = this.blink_elapsed_ms.saturating_add(16);
                            if this.blink_elapsed_ms >= CURSOR_BLINK_PERIOD_MS {
                                this.blink_elapsed_ms = 0;
                                this.cursor_blink_on = !this.cursor_blink_on;
                                should_notify = true;
                            }
                        }
                        if should_notify {
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
            }
        })
        .detach();

        cx.on_release(|this, app| {
            let images: Vec<_> = this.image_cache.drain().map(|(_, image)| image).collect();
            // Release may run while the current window is temporarily absent from
            // App.windows. Defer until the update finishes so its atlas is covered.
            app.defer(move |app| {
                for image in images {
                    app.drop_image(image, None);
                }
            });
        })
        .detach();

        // Seed ghost history from the local shell's history file only; remote
        // transports have no readable local history.
        let history = if session.profile.transport == TransportKind::Local {
            History::load_local(session.profile.shell.as_deref())
        } else {
            History::default()
        };

        // Wake the view as soon as the session publishes a frame. The 16 ms
        // pump above polls, but a saturated draw loop can delay a foreground
        // timer for hundreds of milliseconds; this channel is woken by the
        // session thread itself, so an idle UI redraws without that wait.
        // `render` applies the newest snapshot, so a dropped or coalesced event
        // only means a missed wake-up, never stale content. Nothing else reads
        // this receiver today; consuming it keeps the bounded channel drained.
        let frame_events = session.events().clone();
        cx.spawn(async move |weak: gpui::WeakEntity<Self>, cx| {
            while let Ok(event) = frame_events.recv().await {
                if matches!(event, term_core::SessionEvent::FrameUpdated(_)) {
                    let keep_going = weak
                        .update(cx, |this, cx| {
                            if this.sync_latest_snapshot() {
                                cx.notify();
                            }
                        })
                        .is_ok();
                    if !keep_going {
                        break;
                    }
                }
            }
        })
        .detach();

        Self {
            element_id: SharedString::from(format!("alacritty-term-{tab_id}")),
            tab_id,
            title,
            session,
            focus_handle,
            workspace_key_handler: None,
            workspace_focus_handler: None,
            workspace_context_handler: None,
            workspace_status_handler: None,
            context_line: None,
            context_line_row: None,
            context_line_frame: None,
            theme,
            font_family: SharedString::from(BUNDLED_TERMINAL_FONT_FAMILY),
            font_family_override: None,
            font_fallbacks: None,
            font_size_px,
            font_ligatures: DEFAULT_TERMINAL_FONT_LIGATURES,
            render_bold: true,
            cursor_style_override: None,
            cursor_blink_enabled: true,
            background_alpha: 255,
            gutter_mode,
            snapshot,
            selection_anchor: None,
            selection_head: None,
            selection_abs: None,
            drag_autoscroll: None,
            drag_autoscroll_col: 0,
            drag_autoscroll_epoch: 0,
            selection_abs_text: None,
            all_selection: None,
            frozen_selection: None,
            all_selection_epoch: 0,
            all_selection_pending: false,
            picked_abs_line: None,
            mouse_down_pos: None,
            hovered_link: None,
            link_hover_position: None,
            pressed_link: None,
            is_selecting: false,
            mouse_grab: None,
            last_mouse_cell: None,
            pressed_terminal_keys: HashMap::new(),
            keyboard_focus_listener_installed: false,
            sb_hovered: false,
            sb_dragging: None,
            wheel_accum: 0.0,
            cursor_blink_on: true,
            blink_elapsed_ms: 0,
            find_caret_blink: term_ui::CaretBlink::new(),
            find_focused: false,
            find_caret_active: false,
            find_open: false,
            find_query: String::new(),
            find_cursor: 0,
            find_anchor: 0,
            find_dragging: false,
            find_viewport: term_ui::TextViewport::default(),
            ime_preedit: String::new(),
            marked_text: String::new(),
            find_all: false,
            highlight_keywords: true,
            keyword_cache: HashMap::new(),
            image_cache: HashMap::new(),
            last_grid_dims: (cols, rows),
            last_bounds: None,
            last_gutter_bounds: None,
            last_cell_metrics: None,
            metrics_key: None,
            grid_buf: Vec::new(),
            grid_snap: None,
            history,
            ghost_enabled: true,
            last_input_line: None,
            pending_cmd: None,
            pending_cwd: None,
            accepted_at_revision: None,
        }
    }

    /// Feed a freshly published snapshot into the prompt-transition state machine.
    ///
    /// `self.snapshot` is still the previous frame here, so it supplies `was`.
    fn observe_prompt(&mut self, new: &TerminalSnapshot) {
        let was = self.snapshot.prompt.at_prompt;
        let now = new.prompt.at_prompt;
        match capture_step(
            was,
            now,
            self.last_input_line.as_ref().map(|line| line.text.as_str()),
        ) {
            Capture::SeedPending(cmd) => {
                self.pending_cmd = Some(cmd);
                // The old snapshot still holds the cwd the command was typed in.
                self.pending_cwd = self.snapshot.cwd.as_deref().map(str::to_owned);
            }
            Capture::End => {
                let cwd = self.pending_cwd.take();
                if let Some(cmd) = self.pending_cmd.take()
                    && !cmd.trim().is_empty()
                {
                    self.history
                        .record(&cmd, cwd.as_deref(), None, new.prompt.exit_code);
                }
            }
            Capture::None => {}
        }
        self.last_input_line = if now {
            prompt::read_input_line(new, &new.prompt, &new.cursor)
        } else {
            None
        };
    }

    /// Apply a freshly published snapshot to the view.
    ///
    /// Called from `render` as well as the update pump: whichever runs first
    /// applies the frame, so the painter always sees the newest grid even when
    /// the foreground update task is starved by a busy draw loop.
    fn apply_snapshot(&mut self, snap: Arc<TerminalSnapshot>) {
        // An absolute mouse selection tracks the scrollback itself, so it
        // survives viewport scrolling (including our own auto-scroll). Only
        // viewport-relative selections need freezing against a new frame.
        if self.selection_abs.is_none() {
            // Freeze the selected text against the original frame before mapping
            // its buffer rows to a newly scrolled viewport.
            if self.frozen_selection.is_none()
                && let Some((a, b)) = self.selection_anchor.zip(self.selection_head)
                && (a != b || self.all_selection.is_some())
            {
                self.frozen_selection = Some(selection::FrozenSelection::new(
                    self.snapshot.clone(),
                    a,
                    b,
                    self.all_selection.is_some(),
                ));
            }
            if self
                .frozen_selection
                .as_ref()
                .is_some_and(|s| !s.valid_for(&snap))
            {
                self.clear_selection();
            } else if self.is_selecting && self.snapshot.scrollbar.offset != snap.scrollbar.offset {
                // Mouse coordinates are viewport-local: finish a drag before the
                // viewport changes instead of extending it into unrelated cells.
                self.is_selecting = false;
            }
        }
        // Observe with the OLD snapshot still in place as `was`.
        self.observe_prompt(&snap);
        self.snapshot = snap;
        if key_debug_enabled() {
            eprintln!(
                "KEYDBG frame rev={} offset={} t={:?}",
                self.snapshot.revision,
                self.snapshot.scrollbar.offset,
                std::time::Instant::now()
            );
        }
        self.hovered_link = self.link_hover_position.and_then(|p| self.link_at_point(p));
        self.cursor_blink_on = true;
        self.blink_elapsed_ms = 0;
    }

    /// Pull the session's latest frame into `self.snapshot`.
    ///
    /// Returns `true` when a newer revision was applied.
    fn sync_latest_snapshot(&mut self) -> bool {
        let snap = self.session.snapshot();
        if snap.revision == self.snapshot.revision {
            return false;
        }
        self.apply_snapshot(snap);
        true
    }

    fn reset_cursor_blink(&mut self) {
        self.cursor_blink_on = true;
        self.blink_elapsed_ms = 0;
    }

    /// An activity event on the find bar (focus, typing, navigation, paste,
    /// IME edit, click positioning, drag-select, programmatic rewrite): show
    /// the find caret and restart its blink phase. Does not touch the terminal
    /// cursor, whose blink is driven by its own 528ms pump.
    fn reset_find_caret(&mut self) {
        self.find_caret_blink.reset();
    }

    /// Move keyboard sub-focus from the find input back to the terminal grid:
    /// the caret and selection highlight hide and typing reaches the shell.
    fn leave_find_input(&mut self, cx: &mut Context<Self>) {
        if self.find_open && (self.find_focused || self.find_caret_active) {
            self.find_focused = false;
            self.find_caret_active = false;
            cx.notify();
        }
    }

    /// One global-tick step for the find-bar caret; flips the phase only while
    /// the find bar is open and truly focused in an active window, so an
    /// unfocused or inactive surface never toggles or notifies. Called from
    /// the single 530ms tick in the application shell, never from a private
    /// timer.
    pub fn tick_caret(&mut self, cx: &mut Context<Self>) {
        if self.find_open && self.find_caret_active {
            self.find_caret_blink.tick();
            cx.notify();
        }
    }

    /// Whether the find-bar caret should be painted: the find bar is open and
    /// focused, the window is OS-active, the selection is collapsed and the
    /// blink phase is visible. Render-time focus facts are the source of
    /// truth, and the terminal cursor's blink state is irrelevant here.
    #[doc(hidden)]
    #[must_use]
    pub fn find_caret_paintable(&self, focus: term_ui::CaretFocus) -> bool {
        let cursor = self.find_cursor.min(self.find_query.len());
        let anchor = self.find_anchor.min(self.find_query.len());
        let selection = (cursor != anchor).then(|| (cursor.min(anchor), cursor.max(anchor)));
        focus.caret_paintable(
            self.find_open && self.find_focused,
            selection,
            self.find_caret_blink.visible(),
        )
    }

    /// The find field's selection as `(anchor, cursor)` byte offsets, clamped
    /// to the query. The data is always kept, blurred or not.
    #[doc(hidden)]
    #[must_use]
    pub fn find_selection(&self) -> (usize, usize) {
        let len = self.find_query.len();
        (self.find_anchor.min(len), self.find_cursor.min(len))
    }

    /// Whether the terminal cursor itself is painted this frame: visible in
    /// the VT snapshot and either the 528ms cursor phase is on or blinking is
    /// disabled. Independent of the find-bar caret.
    #[doc(hidden)]
    #[must_use]
    pub fn terminal_cursor_paintable(&self) -> bool {
        self.snapshot.cursor.visible && (self.cursor_blink_on || !self.cursor_blink_enabled)
    }

    fn last_written_row(snapshot: &TerminalSnapshot) -> Option<usize> {
        snapshot.last_written_viewport_row()
    }

    /// Resolves `(logical_start_row, row_count)` in the current viewport if `viewport_row`
    /// belongs to a written normal-buffer line (including soft-wrapped continuation rows).
    /// In `alacritty_terminal`, `row.wrapped == true` on row `r` means row `r` soft-wraps into `r + 1`.
    pub fn logical_line_span(
        snapshot: &TerminalSnapshot,
        viewport_row: usize,
    ) -> Option<(usize, usize)> {
        if snapshot.modes.alternate_screen || viewport_row >= snapshot.rows.len() {
            return None;
        }
        let mut start = viewport_row;
        while start > 0 && snapshot.rows.get(start - 1).is_some_and(|r| r.wrapped) {
            start -= 1;
        }
        let last_written = Self::last_written_row(snapshot)?;
        if start > last_written {
            return None;
        }
        let mut end = viewport_row;
        while end + 1 < snapshot.rows.len() && snapshot.rows.get(end).is_some_and(|r| r.wrapped) {
            end += 1;
        }
        Some((start, end - start + 1))
    }

    pub fn pick_viewport_row(&mut self, viewport_row: usize) {
        if let Some((start, _)) = Self::logical_line_span(&self.snapshot, viewport_row) {
            self.picked_abs_line = Some(self.snapshot.scrollbar.offset + start);
        } else {
            self.picked_abs_line = None;
        }
    }

    fn picked_viewport_rows(&self) -> Option<(usize, usize)> {
        if self.snapshot.modes.alternate_screen {
            return None;
        }
        let abs_start = self.picked_abs_line?;
        let scroll_base = self.snapshot.scrollbar.offset;
        let total_vp_rows = self.snapshot.size.rows as usize;
        let last_written = Self::last_written_row(&self.snapshot)?;
        let first = (abs_start as isize) - (scroll_base as isize);
        if first < 0 || first >= total_vp_rows as isize {
            return None;
        }
        let start = first as usize;
        if start > last_written || start >= self.snapshot.rows.len() {
            return None;
        }
        let mut end = start;
        while end + 1 < self.snapshot.rows.len()
            && self.snapshot.rows.get(end).is_some_and(|r| r.wrapped)
        {
            end += 1;
        }
        let to = (end + 1).min(total_vp_rows);
        (to > start).then_some((start, to - start))
    }

    pub fn set_theme(&mut self, theme: MetroTheme, cx: &mut Context<Self>) {
        self.session.apply_scheme(theme.terminal.clone());
        self.theme = theme;
        cx.notify();
    }

    pub fn set_font_size(&mut self, size_px: f32, cx: &mut Context<Self>) {
        self.font_size_px = size_px.round().clamp(10.0, 24.0);
        self.last_cell_metrics = None;
        self.metrics_key = None;
        cx.notify();
    }

    pub fn toggle_find(&mut self, cx: &mut Context<Self>) {
        self.ime_preedit.clear();
        if !self.find_open
            && self.all_selection.is_none()
            && let Some(selection) = self.selected_text()
            && !selection.contains(['\r', '\n'])
            && selection.chars().count() <= 200
        {
            self.find_query = selection;
        }
        self.find_open = !self.find_open;
        self.find_focused = self.find_open;
        self.find_caret_active = self.find_open;
        self.find_cursor = self.find_query.len();
        self.find_anchor = self.find_cursor;
        // Opening/closing the find bar is an activity event: a freshly focused
        // find bar shows its caret immediately.
        self.reset_find_caret();
        self.session.set_search(if self.find_open {
            self.find_query.clone()
        } else {
            String::new()
        });
        cx.notify();
    }

    fn insert_find_text(&mut self, lo: usize, hi: usize, text: &str) {
        let room = 1024usize.saturating_sub(self.find_query.len() - (hi - lo));
        let mut end = text.len().min(room);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        self.find_query.replace_range(lo..hi, &text[..end]);
        self.find_cursor = lo + end;
        self.find_anchor = self.find_cursor;
        self.reset_find_caret();
    }

    fn report_selection_capture_failure(&self, cx: &mut Context<Self>) {
        if let Some(handler) = self.workspace_status_handler.clone() {
            let message = i18n("Selection could not be captured; try again.").to_owned();
            cx.defer(move |app| handler(&message, app));
        }
    }

    /// Discard viewport and all-buffer selection, including any pending capture.
    pub fn clear_selection(&mut self) {
        self.selection_anchor = None;
        self.selection_head = None;
        self.selection_abs = None;
        self.selection_abs_text = None;
        self.cancel_drag_autoscroll();
        self.all_selection = None;
        self.frozen_selection = None;
        self.all_selection_epoch = self.all_selection_epoch.wrapping_add(1);
        self.is_selecting = false;
    }

    /// Absolute scrollback row for a viewport row, in the same coordinate as
    /// [`term_vt::alacritty::extract_abs_selection`].
    fn abs_row(&self, viewport_row: u16) -> i32 {
        self.snapshot.scrollbar.offset as i32 + i32::from(viewport_row)
    }

    /// Store the active mouse selection in absolute coordinates and mirror it
    /// into the viewport fields used by painting.
    fn set_selection_abs(&mut self, anchor: (u16, i32), head: (u16, i32)) {
        self.selection_abs = Some((anchor.0, anchor.1, head.0, head.1));
        self.selection_abs_text = None;
        self.selection_anchor = Some((anchor.0, self.viewport_row(anchor.1)));
        self.selection_head = Some((head.0, self.viewport_row(head.1)));
    }

    fn viewport_row(&self, abs_row: i32) -> u16 {
        let rows = i32::from(self.snapshot.size.rows.saturating_sub(1));
        (abs_row - self.snapshot.scrollbar.offset as i32).clamp(0, rows) as u16
    }

    fn selection_abs_is_empty(&self) -> bool {
        self.selection_abs
            .is_none_or(|(ac, ar, hc, hr)| (ac, ar) == (hc, hr))
    }

    /// Capture the absolute selection's text once, on release, for copy and
    /// occurrence highlighting.
    fn cache_selection_abs_text(&mut self) {
        let Some((ac, ar, hc, hr)) = self.selection_abs else {
            self.selection_abs_text = None;
            return;
        };
        if (ac, ar) == (hc, hr) {
            self.selection_abs_text = None;
            return;
        }
        let text = term_vt::alacritty::extract_abs_selection(
            &self.session.term_handle(),
            (ac, ar),
            (hc, hr),
        );
        self.selection_abs_text = text.filter(|text| !text.trim().is_empty()).map(Arc::from);
    }

    fn cancel_drag_autoscroll(&mut self) {
        if self.drag_autoscroll.take().is_some() {
            self.drag_autoscroll_epoch = self.drag_autoscroll_epoch.wrapping_add(1);
        }
    }

    /// Start (or redirect) auto-scrolling while a drag sits past an edge.
    fn set_drag_autoscroll(&mut self, dir: i32, col: u16, cx: &mut Context<Self>) {
        let was_idle = self.drag_autoscroll.is_none();
        self.drag_autoscroll = Some(dir);
        self.drag_autoscroll_col = col;
        if !was_idle {
            return;
        }
        self.drag_autoscroll_epoch = self.drag_autoscroll_epoch.wrapping_add(1);
        let epoch = self.drag_autoscroll_epoch;
        cx.spawn(async move |weak: gpui::WeakEntity<Self>, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let keep_going = weak
                    .update(cx, |this, cx| this.drag_autoscroll_tick(epoch, cx))
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    /// One auto-scroll step: move the viewport one row and grow the selection
    /// to the new edge. Returns whether the timer should keep ticking.
    fn drag_autoscroll_tick(&mut self, epoch: u64, cx: &mut Context<Self>) -> bool {
        if epoch != self.drag_autoscroll_epoch || !self.is_selecting {
            self.drag_autoscroll = None;
            return false;
        }
        let Some(dir) = self.drag_autoscroll else {
            return false;
        };
        let sb = self.snapshot.scrollbar;
        let max_offset = sb.total_rows.saturating_sub(sb.viewport_rows);
        // `offset` grows toward the live edge, so +1 (below) scrolls newer.
        let at_limit = (dir > 0 && sb.offset >= max_offset) || (dir < 0 && sb.offset == 0);
        let Some((ac, ar, _, hr)) = self.selection_abs else {
            self.drag_autoscroll = None;
            return false;
        };
        if !at_limit {
            self.session.scroll(ScrollCommand::Delta(dir as isize));
            let head_row = hr + dir;
            let head_col = self.drag_autoscroll_col;
            self.set_selection_abs((ac, ar), (head_col, head_row));
            // Keep the viewport endpoint on the edge the pointer is past.
            let edge = if dir < 0 {
                0
            } else {
                self.snapshot.size.rows.saturating_sub(1)
            };
            self.selection_head = Some((head_col, edge));
        }
        cx.notify();
        true
    }

    /// Select a frozen capture of the active screen and retained history.
    /// At most one capture can be outstanding for this terminal view.
    pub fn select_all_retained(&mut self, cx: &mut Context<Self>) {
        if self.all_selection_pending {
            return;
        }
        self.clear_selection();
        self.picked_abs_line = None;
        self.all_selection_pending = true;
        let epoch = self.all_selection_epoch;
        let reply = self.session.capture_all_selection();
        cx.spawn(async move |weak: gpui::WeakEntity<Self>, cx| {
            let response = reply.recv().await;
            let _ = weak.update(cx, |this, cx| {
                this.all_selection_pending = false;
                let Ok(Ok((captured, text))) = response else {
                    if this.all_selection_epoch == epoch {
                        this.report_selection_capture_failure(cx);
                    }
                    cx.notify();
                    return;
                };
                if this.all_selection_epoch != epoch || text.trim().is_empty() {
                    cx.notify();
                    return;
                }
                let current = this.session.snapshot();
                let same = captured.size == current.size
                    && captured.scrollbar.offset == current.scrollbar.offset
                    && captured.scrollbar.total_rows == current.scrollbar.total_rows
                    && captured.modes.alternate_screen == current.modes.alternate_screen
                    && captured.rows.len() == current.rows.len()
                    && captured
                        .rows
                        .iter()
                        .zip(current.rows.iter())
                        .all(|(a, b)| a.row_id == b.row_id && a.content_hash == b.content_hash);
                if !same {
                    this.report_selection_capture_failure(cx);
                    cx.notify();
                    return;
                }
                this.snapshot = current;
                this.selection_anchor = Some((0, 0));
                this.selection_head = Some((
                    this.snapshot.size.cols.saturating_sub(1),
                    this.snapshot.size.rows.saturating_sub(1),
                ));
                this.all_selection = Some(Arc::from(text));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    #[must_use]
    pub fn has_selection(&self) -> bool {
        self.all_selection.is_some()
            || !self.selection_abs_is_empty()
            || self.selected_text().is_some()
    }

    #[must_use]
    pub fn selected_text_len(&self) -> Option<usize> {
        self.all_selection
            .as_ref()
            .map(|text| text.len())
            .or_else(|| self.selected_text().map(|text| text.len()))
    }

    pub fn selected_text(&self) -> Option<String> {
        if let Some(text) = &self.all_selection {
            return Some(text.to_string());
        }
        if let Some((ac, ar, hc, hr)) = self.selection_abs {
            // A live drag would take the terminal lock every frame; the text is
            // captured once on release instead.
            if (ac, ar) == (hc, hr) || self.is_selecting {
                return None;
            }
            return self.selection_abs_text.as_deref().map(str::to_owned);
        }
        let a = self.selection_anchor?;
        let b = self.selection_head?;
        if a == b {
            return None;
        }
        let text = self.frozen_selection.as_ref().map_or_else(
            || self.snapshot.extract_viewport_selection(a, b),
            selection::FrozenSelection::text,
        );
        if text.trim().is_empty() {
            None
        } else {
            Some(text)
        }
    }

    /// Visible inclusive selection endpoints, clipped to the current viewport.
    #[must_use]
    pub fn visible_selection(&self) -> Option<((u16, u16), (u16, u16))> {
        if self.selection_abs.is_some() {
            return self.abs_selection_viewport();
        }
        if let Some(selection) = &self.frozen_selection {
            return selection.visible(&self.snapshot);
        }
        let (a, b) = self.selection_anchor.zip(self.selection_head)?;
        (a != b || self.all_selection.is_some()).then_some((a, b))
    }

    /// Clip an absolute selection to the current viewport, returning the
    /// visible inclusive endpoints or `None` when it is off-screen.
    fn abs_selection_viewport(&self) -> Option<((u16, u16), (u16, u16))> {
        clip_abs_selection(
            self.selection_abs?,
            self.snapshot.scrollbar.offset,
            self.snapshot.size.rows,
            self.snapshot.size.cols,
        )
    }

    // The prompt values are produced and covered by `term-vt`'s OSC 133/633
    // parser tests; these accessors only project the published snapshot for the
    // Phase 4B prompt editor.
    /// Whether shell integration reports the prompt is ready for input.
    #[must_use]
    pub fn at_prompt(&self) -> bool {
        self.snapshot.prompt.at_prompt
    }

    pub fn copy_selection(&self, cx: &mut Context<Self>) -> bool {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            return true;
        }
        false
    }

    pub fn paste_from_clipboard(&mut self, cx: &mut Context<Self>) {
        if let Some(item) = cx.read_from_clipboard()
            && let Some(text) = item.text()
        {
            self.reset_cursor_blink();
            self.session.send_paste(text);
            cx.notify();
        }
    }

    pub fn set_font_ligatures(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.font_ligatures != enabled {
            self.font_ligatures = enabled;
            cx.notify();
        }
    }

    /// Selects the terminal primary family; `None` restores the automatic stack. An unknown
    /// family still resolves safely through `resolve_terminal_font_stack`.
    pub fn set_font_choice(&mut self, family: Option<SharedString>, cx: &mut Context<Self>) {
        if self.font_family_override.as_ref() != family.as_ref() {
            self.font_family_override = family;
            cx.notify();
        }
    }

    pub fn set_render_bold(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.render_bold != enabled {
            self.render_bold = enabled;
            cx.notify();
        }
    }

    pub fn set_cursor_style(&mut self, shape: Option<VtCursorShape>, cx: &mut Context<Self>) {
        if self.cursor_style_override != shape {
            self.cursor_style_override = shape;
            cx.notify();
        }
    }

    pub fn set_cursor_blink(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.cursor_blink_enabled != enabled {
            self.cursor_blink_enabled = enabled;
            self.reset_cursor_blink();
            cx.notify();
        }
    }

    /// Terminal-area background opacity in percent (50..=100). Fully opaque disables blending.
    pub fn set_background_opacity(&mut self, percent: u8, cx: &mut Context<Self>) {
        let alpha = u16::from(percent.clamp(50, 100)) * 255 / 100;
        let alpha = alpha.min(255) as u8;
        if self.background_alpha != alpha {
            self.background_alpha = alpha;
            cx.notify();
        }
    }

    fn resolve_and_measure_metrics(&mut self, window: &Window) -> CellMetrics {
        let key = (
            self.font_family_override.clone(),
            self.font_size_px,
            self.font_ligatures,
            window.scale_factor(),
        );
        if self.metrics_key.as_ref() == Some(&key)
            && let Some(metrics) = self.last_cell_metrics
        {
            return metrics;
        }
        let (family, fallbacks) =
            resolve_terminal_font_stack(window, self.font_family_override.as_deref());
        self.font_family = family.clone();
        self.font_fallbacks = Some(fallbacks);

        let m = measure_terminal_cell_metrics(
            window,
            &family,
            &self.font_fallbacks,
            self.font_size_px,
            self.font_ligatures,
        );
        self.last_cell_metrics = Some(m);
        self.metrics_key = Some(key);
        m
    }

    fn fallback_metrics(&self) -> CellMetrics {
        frame_metrics(self.last_cell_metrics, self.font_size_px)
    }

    /// Build the per-frame inputs for the ported renderer.
    ///
    /// Selection, search hits, hovered links and keyword colouring become one
    /// [`render::cell::RowOverlay`] per viewport row. Images are left for the
    /// element to place once it knows the laid-out [`render::element::CellGeom`].
    /// `focused` is left `false` here because focus is a per-window fact that
    /// only the element's prepaint/paint passes can read.
    ///
    /// The overlays (and the gutter) derive from `self.snapshot`, while the grid
    /// derives from the live `Term`, so overlays can lag one frame; Phase 3
    /// moves selection onto the `Term`.
    #[must_use]
    pub fn render_frame(&self, _cx: &App) -> render::RenderFrame {
        let metrics = self.fallback_metrics();
        let rows = usize::from(self.snapshot.size.rows);
        let cols = usize::from(self.snapshot.size.cols);
        let keyword_runs: Vec<Arc<[VtStyleRun]>> = if self.highlight_keywords {
            self.snapshot
                .rows
                .iter()
                .map(|row| {
                    self.keyword_cache
                        .get(&row.row_id)
                        .filter(|(hash, mode, _)| {
                            *hash == row.content_hash && *mode == self.theme.mode
                        })
                        .map_or_else(
                            || Arc::from(highlight::colored_runs(row, self.theme.mode)),
                            |entry| Arc::clone(&entry.2),
                        )
                })
                .collect()
        } else {
            Vec::new()
        };
        let visible_selection = self.visible_selection();
        let selection_matches = if !self.find_open && self.all_selection.is_none() {
            match (self.selected_text(), visible_selection) {
                (Some(text), Some((a, b))) => self.snapshot.other_selection_matches(&text, a, b),
                _ => Vec::new(),
            }
        } else {
            Vec::new()
        };
        let overlays = build_row_overlays(
            rows,
            cols,
            &self.snapshot,
            visible_selection,
            &selection_matches,
            &self.snapshot.search,
            self.find_open,
            self.find_all,
            &self.find_query,
            self.hovered_link.as_ref(),
            self.highlight_keywords,
            &keyword_runs,
            self.theme.mode,
        );
        let cursor_style_override = self.cursor_style_override.map(|shape| match shape {
            VtCursorShape::Bar => render::cell::CursorStyle::Bar,
            VtCursorShape::Underline => render::cell::CursorStyle::Underline,
            VtCursorShape::HollowBlock => render::cell::CursorStyle::HollowBlock,
            VtCursorShape::Block => render::cell::CursorStyle::Block,
        });
        render::RenderFrame {
            font: Font {
                family: self.font_family.clone(),
                features: terminal_font_features(self.font_ligatures),
                fallbacks: self.font_fallbacks.clone(),
                weight: FontWeight::NORMAL,
                style: FontStyle::Normal,
            },
            font_bold: None,
            font_italic: None,
            font_size: metrics.font_size,
            line_height: metrics.cell_h,
            cell_width: metrics.cell_w,
            cursor_h: metrics.cursor_h,
            cursor_fill: to_hsla(self.theme.terminal.cursor.with_alpha(0xe8)),
            cursor_style_override,
            colors: render::color::PaintColors::from_theme(&self.theme),
            term: self.session.term_handle(),
            overlays,
            rows,
            cols,
            dim: 1.0,
            under: gpui::Rgba::from(to_hsla(self.theme.terminal.background)),
            must_block: self.last_cell_metrics.is_none(),
            marked_text: self.marked_text.clone(),
            cursor_visible: self.terminal_cursor_paintable(),
            focused: false,
            render_bold: self.render_bold,
            background_alpha: self.background_alpha,
            picked_rows: self.picked_viewport_rows(),
            picked_row_bg: to_hsla(self.theme.ui.terminal_line_highlight),
            images: Vec::new(),
            ghost: if self.accepted_at_revision == Some(self.snapshot.revision) {
                None
            } else {
                prompt::compute_ghost(&self.snapshot, &self.history, self.ghost_enabled)
            },
        }
    }

    /// Place this frame's images for the element's laid-out cell geometry.
    ///
    /// `VtImage::viewport_row`/`viewport_col` are already viewport-relative, so
    /// [`render::image::image_bounds`] maps them straight onto the grid (do not
    /// use the absolute-scrollback `image_rect` here).
    #[must_use]
    pub fn image_placements(
        &self,
        geom: &render::element::CellGeom,
        scale_factor: f32,
    ) -> Vec<render::image::ImagePlacement> {
        self.snapshot
            .images
            .iter()
            .filter_map(|image| {
                let texture = self.image_cache.get(&image.pixels.generation)?;
                let texture_size = texture.size(0);
                let (dest, whole) =
                    render::image::image_dest_and_source(render::image::ImagePlacementInput {
                        geom,
                        image,
                        cell_width_px: self.snapshot.size.cell_width_px,
                        cell_height_px: self.snapshot.size.cell_height_px,
                        texture_w: texture_size.width.0 as f32,
                        texture_h: texture_size.height.0 as f32,
                        ring: (texture_size.width.0 as f32 - image.pixels.width as f32) / 2.0,
                        scale_factor,
                    })?;
                Some((image.layer, dest, whole, Arc::clone(texture)))
            })
            .collect()
    }

    fn point_to_grid(&self, position: Point<Pixels>) -> Option<(u16, u16, f32, f32)> {
        let bounds = self.last_bounds?;
        let m = self.fallback_metrics();
        let rel_x = (position.x - bounds.origin.x).max(px(0.0));
        let rel_y = (position.y - bounds.origin.y).max(px(0.0));
        let col =
            ((rel_x / m.cell_w).floor() as u16).min(self.snapshot.size.cols.saturating_sub(1));
        let row =
            ((rel_y / m.cell_h).floor() as u16).min(self.snapshot.size.rows.saturating_sub(1));
        let cw_px = (m.cell_w / px(1.0)).round().max(6.0);
        let ch_px = (m.cell_h / px(1.0)).round().max(12.0);
        let px_x = (f32::from(col) + 0.5) * cw_px;
        let px_y = (f32::from(row) + 0.5) * ch_px;
        Some((col, row, px_x, px_y))
    }

    /// Window coordinate of the center of a visible terminal cell, when laid out.
    #[must_use]
    pub fn viewport_cell_center(&self, col: u16, row: u16) -> Option<Point<Pixels>> {
        let bounds = self.last_bounds?;
        if col >= self.snapshot.size.cols || row >= self.snapshot.size.rows {
            return None;
        }
        let metrics = self.fallback_metrics();
        let pos = point(
            bounds.origin.x + metrics.cell_w * (f32::from(col) + 0.5),
            bounds.origin.y + metrics.cell_h * (f32::from(row) + 0.5),
        );
        bounds.contains(&pos).then_some(pos)
    }

    fn link_at_point(&self, position: Point<Pixels>) -> Option<VtLink> {
        let bounds = self.last_bounds?;
        link_at_position(&self.snapshot, bounds, self.fallback_metrics(), position)
    }

    /// Update the hovered link from a pointer position over the grid.
    ///
    /// `inside` is the element hitbox: an occluding overlay (the scrollbar
    /// track) leaves the pointer outside it, so the hover is cleared instead of
    /// underlining a link the pointer cannot reach.
    fn hover_link_at(&mut self, position: Point<Pixels>, inside: bool, cx: &mut Context<Self>) {
        let hovered = if inside {
            self.link_at_point(position)
        } else {
            None
        };
        // The position is remembered even when no link is under it, so a later
        // snapshot update can re-test the same point; it does not affect paint.
        self.link_hover_position = inside.then_some(position);
        if self.hovered_link != hovered {
            self.hovered_link = hovered;
            cx.notify();
        }
    }

    /// Drop the link hover, e.g. when the pointer leaves the grid.
    fn clear_hovered_link(&mut self, cx: &mut Context<Self>) {
        // Take both: leaving the position behind would let the next snapshot
        // update resurrect the hover while the pointer is outside.
        let had_link = self.hovered_link.take().is_some();
        let had_pos = self.link_hover_position.take().is_some();
        if had_link || had_pos {
            cx.notify();
        }
    }

    /// Open the link under a left click that started on `pressed`.
    ///
    /// Ctrl/Cmd is the link modifier; the release must still be over the same
    /// link so a drag away cancels the open.
    fn open_link_at(
        &mut self,
        position: Point<Pixels>,
        pressed: &str,
        mods: gpui::Modifiers,
        cx: &mut Context<Self>,
    ) {
        if (mods.control || mods.platform)
            && self
                .link_at_point(position)
                .is_some_and(|link| link.url == pressed)
        {
            // GPUI delegates a validated HTTP(S) URL to the platform, without a shell.
            cx.open_url(pressed);
        }
        cx.notify();
    }

    fn build_mouse_input(
        &self,
        position: Point<Pixels>,
        action: VtMouseAction,
        button: Option<VtMouseButton>,
        mods: gpui::Modifiers,
    ) -> Option<VtMouseInput> {
        let (col, row, _, _) = self.point_to_grid(position)?;
        Some(self.build_mouse_input_at(col, row, action, button, mods))
    }

    /// Build a report for a grid cell the element already hit-tested with its
    /// own [`render::element::CellGeom`], avoiding a second, lagging layout
    /// lookup through `last_bounds`.
    fn build_mouse_input_at(
        &self,
        col: u16,
        row: u16,
        action: VtMouseAction,
        button: Option<VtMouseButton>,
        mods: gpui::Modifiers,
    ) -> VtMouseInput {
        let m = self.fallback_metrics();
        let cw_px = (m.cell_w / px(1.0)).round().max(6.0) as u16;
        let ch_px = (m.cell_h / px(1.0)).round().max(12.0) as u16;
        VtMouseInput {
            action,
            button,
            modifiers: VtModifiers {
                shift: mods.shift,
                control: mods.control,
                alt: mods.alt,
                super_key: mods.platform,
            },
            col,
            row,
            pixel_x: (f32::from(col) + 0.5) * f32::from(cw_px),
            pixel_y: (f32::from(row) + 0.5) * f32::from(ch_px),
            cell_width_px: cw_px,
            cell_height_px: ch_px,
        }
    }

    /// Whether the application has asked for mouse reports.
    fn mouse_mode(&self) -> bool {
        self.snapshot.modes.mouse_reporting
    }

    /// The live negotiated `TermMode`. Drag/motion and application-cursor
    /// flags are not part of the published snapshot, so read the shared `Term`
    /// without blocking: if the session worker holds the lock, fall back to the
    /// snapshot's booleans rather than stalling the frame.
    fn term_mode(&self) -> TermMode {
        let term = self.session.term_handle();
        match term.try_lock_unfair() {
            Some(term) => *term.mode(),
            None => {
                let mut mode = TermMode::empty();
                if self.snapshot.modes.mouse_reporting {
                    mode.insert(TermMode::MOUSE_MODE);
                }
                if self.snapshot.modes.alternate_screen {
                    mode.insert(TermMode::ALT_SCREEN);
                }
                if self.snapshot.modes.alt_scroll {
                    mode.insert(TermMode::ALTERNATE_SCROLL);
                }
                mode
            }
        }
    }

    /// Forward a button press to the application.
    ///
    /// Only called while mouse reporting is active and Shift is not held (the
    /// element decides that with [`should_show_context_menu`]). The press arms
    /// the grab so only this pane's own release and drag are reported.
    pub fn mouse_press(
        &mut self,
        button: MouseButton,
        col: usize,
        row: usize,
        mods: &gpui::Modifiers,
    ) {
        let Some(vt_button) = vt_mouse_button(button) else {
            return;
        };
        if !self.mouse_mode() {
            return;
        }
        let (col, row) = (col as u16, row as u16);
        self.last_mouse_cell = Some((col, row));
        self.mouse_grab = Some(button);
        let input =
            self.build_mouse_input_at(col, row, VtMouseAction::Press, Some(vt_button), *mods);
        self.session.send_mouse(input);
    }

    /// Forward the release of a press this pane reported.
    ///
    /// A button let go anywhere else in the window is not this program's to
    /// hear, so a release without a matching grab is dropped.
    pub fn mouse_release(
        &mut self,
        button: MouseButton,
        col: usize,
        row: usize,
        mods: &gpui::Modifiers,
    ) {
        if self.mouse_grab != Some(button) {
            return;
        }
        self.mouse_grab = None;
        let Some(vt_button) = vt_mouse_button(button) else {
            return;
        };
        let input = self.build_mouse_input_at(
            col as u16,
            row as u16,
            VtMouseAction::Release,
            Some(vt_button),
            *mods,
        );
        self.session.send_mouse(input);
    }

    /// Forward a drag that began with a press this pane reported.
    ///
    /// Reports only while the application negotiated drag or motion tracking;
    /// a click-only mode (DEC 1000) receives nothing. Sub-cell jitter is
    /// swallowed by the `last_mouse_cell` check.
    pub fn mouse_drag(
        &mut self,
        button: MouseButton,
        col: usize,
        row: usize,
        mods: &gpui::Modifiers,
    ) {
        if self.mouse_grab != Some(button) || self.last_mouse_cell == Some((col as u16, row as u16))
        {
            return;
        }
        if !self
            .term_mode()
            .intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
        {
            return;
        }
        let Some(vt_button) = vt_mouse_button(button) else {
            return;
        };
        let (col, row) = (col as u16, row as u16);
        self.last_mouse_cell = Some((col, row));
        let input =
            self.build_mouse_input_at(col, row, VtMouseAction::Motion, Some(vt_button), *mods);
        self.session.send_mouse(input);
    }

    /// Report pointer motion with no button held (DEC 1003 only).
    pub fn mouse_motion(&mut self, col: usize, row: usize, mods: &gpui::Modifiers) {
        let (col, row) = (col as u16, row as u16);
        if self.last_mouse_cell == Some((col, row)) {
            return;
        }
        if !self.term_mode().contains(TermMode::MOUSE_MOTION) {
            return;
        }
        self.last_mouse_cell = Some((col, row));
        let input = self.build_mouse_input_at(col, row, VtMouseAction::Motion, None, *mods);
        self.session.send_mouse(input);
    }

    /// No button is down, so no press is still waiting for its release — even
    /// one whose release went to another window and never came back.
    pub fn drop_mouse_grab(&mut self) {
        self.mouse_grab = None;
    }

    fn handle_canvas_mouse_down(
        &mut self,
        button: MouseButton,
        ev: &MouseDownEvent,
        col: u16,
        row: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sb_dragging.is_some() {
            return;
        }
        window.focus(&self.focus_handle, cx);
        self.leave_find_input(cx);
        if let Some(handler) = &self.workspace_focus_handler {
            handler(&self.tab_id, cx);
        }
        self.reset_cursor_blink();

        if button == MouseButton::Left
            && (ev.modifiers.control || ev.modifiers.platform)
            && let Some(link) = self.link_at_point(ev.position)
        {
            self.pressed_link = Some(link.url);
            self.is_selecting = false;
            self.drop_mouse_grab();
            cx.notify();
            return;
        }
        self.pressed_link = None;

        // Forward mouse clicks to TUI apps (`top`, `htop`, `btop`, `vim`,
        // `tmux`, `mc`) unless Shift is held. Shift is the local escape hatch,
        // so the application and the selection path never both see one click.
        if self.mouse_mode() && !ev.modifiers.shift {
            // A Navigate (back/forward) button has no X10 encoding, so
            // `mouse_press` ignores it. Leave the selection untouched rather
            // than clearing it for a button the application never hears.
            if vt_mouse_button(button).is_some() {
                self.is_selecting = false;
                self.clear_selection();
                self.mouse_press(button, usize::from(col), usize::from(row), &ev.modifiers);
            }
            cx.notify();
            return;
        }

        // While mouse reporting is active the unmodified right click belongs
        // to the application; Shift reaches the host menu instead.
        if button == MouseButton::Right
            && should_show_context_menu(self.mouse_mode(), ev.modifiers.shift)
            && let Some(handler) = self.workspace_context_handler.clone()
        {
            self.context_line_row = Some(row);
            self.context_line_frame = Some(self.snapshot.clone());
            self.context_line = Some(usize::from(row)).and_then(|row| {
                let mut start = row;
                while start > 0 && self.snapshot.rows.get(start - 1).is_some_and(|r| r.wrapped) {
                    start -= 1;
                }
                let mut end = row;
                while end + 1 < self.snapshot.rows.len()
                    && self.snapshot.rows.get(end).is_some_and(|r| r.wrapped)
                {
                    end += 1;
                }
                let mut text = String::new();
                for part in self.snapshot.rows.get(start..=end)? {
                    text.push_str(&part.text);
                }
                let line = text.trim_end_matches(' ').to_owned();
                (!line.is_empty()).then_some(line)
            });
            handler(&self.tab_id, ev.position, window, cx);
            cx.notify();
            return;
        }

        match button {
            MouseButton::Left => {
                self.clear_selection();
                self.mouse_down_pos = Some(ev.position);
                let abs = self.abs_row(row);
                if ev.click_count >= 3 {
                    let max_col = self.snapshot.size.cols.saturating_sub(1);
                    self.set_selection_abs((0, abs), (max_col, abs));
                    self.picked_abs_line = None;
                    self.is_selecting = false;
                    self.cache_selection_abs_text();
                    let _ = self.copy_selection(cx);
                } else {
                    self.set_selection_abs((col, abs), (col, abs));
                    self.is_selecting = true;
                }
                cx.notify();
            }
            MouseButton::Middle => {
                self.paste_from_clipboard(cx);
            }
            MouseButton::Right => {
                if !self.copy_selection(cx) {
                    self.paste_from_clipboard(cx);
                } else {
                    self.clear_selection();
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn handle_canvas_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        col: u16,
        row: u16,
        inside: bool,
        cx: &mut Context<Self>,
    ) {
        if self.sb_dragging.is_some() {
            return;
        }
        if ev.pressed_button.is_none() {
            self.hover_link_at(ev.position, inside, cx);
        }
        if self.mouse_mode() && !ev.modifiers.shift {
            match ev.pressed_button {
                Some(button) => {
                    self.mouse_drag(button, usize::from(col), usize::from(row), &ev.modifiers);
                }
                None => {
                    self.drop_mouse_grab();
                    if inside {
                        self.mouse_motion(usize::from(col), usize::from(row), &ev.modifiers);
                    }
                }
            }
            return;
        }
        if ev.pressed_button.is_none() || ev.modifiers.shift {
            // Shift selects locally even mid-grab; never leave a stale grab
            // behind for a release this pane will not report.
            self.drop_mouse_grab();
            // A release the window never saw (e.g. over a native menu) must not
            // leave the drag auto-scrolling forever.
            self.cancel_drag_autoscroll();
        }

        if self.is_selecting {
            let abs = self.abs_row(row);
            if let Some((ac, ar, _, _)) = self.selection_abs {
                self.set_selection_abs((ac, ar), (col, abs));
                self.picked_abs_line = None;
                cx.notify();
            }
            // Auto-scroll while the pointer is past the grid's top/bottom edge.
            if let Some(bounds) = self.last_bounds {
                let dir = if ev.position.y < bounds.origin.y {
                    Some(-1)
                } else if ev.position.y > bounds.origin.y + bounds.size.height {
                    Some(1)
                } else {
                    None
                };
                match dir {
                    Some(dir) => self.set_drag_autoscroll(dir, col, cx),
                    None => self.cancel_drag_autoscroll(),
                }
            }
        }
    }

    fn handle_canvas_mouse_up(
        &mut self,
        button: MouseButton,
        ev: &MouseUpEvent,
        col: u16,
        row: u16,
        cx: &mut Context<Self>,
    ) {
        if self.sb_dragging.is_some() {
            if button == MouseButton::Left {
                self.sb_dragging = None;
                cx.notify();
            }
            return;
        }

        if button == MouseButton::Left
            && let Some(pressed) = self.pressed_link.take()
        {
            self.open_link_at(ev.position, &pressed, ev.modifiers, cx);
            return;
        }

        if self.mouse_mode() && !ev.modifiers.shift {
            self.mouse_release(button, usize::from(col), usize::from(row), &ev.modifiers);
            return;
        }
        self.drop_mouse_grab();

        if button == MouseButton::Left && self.is_selecting {
            self.is_selecting = false;
            self.cancel_drag_autoscroll();
            self.cache_selection_abs_text();
            let has_selection = self.copy_selection(cx);
            let is_plain_click = self.mouse_down_pos.take().is_some_and(|down| {
                let dx = ((ev.position.x - down.x) / px(1.0)).abs();
                let dy = ((ev.position.y - down.y) / px(1.0)).abs();
                dx <= 4.0 && dy <= 4.0
            });
            if !has_selection && is_plain_click {
                if usize::from(row) < usize::from(self.snapshot.size.rows) {
                    self.pick_viewport_row(usize::from(row));
                } else {
                    self.picked_abs_line = None;
                }
                cx.notify();
            }
        }
    }

    /// The terminal modes that shape keyboard encoding.
    ///
    /// Reads the live `Term` without blocking the UI: if the session worker
    /// holds the grid lock, this keystroke is encoded with legacy defaults
    /// rather than stalling the frame.
    pub fn key_flags(&self) -> render::input::KeyFlags {
        let term = self.session.term_handle();
        match term.try_lock_unfair() {
            Some(term) => render::input::KeyFlags::from_mode(term.mode()),
            None => render::input::KeyFlags::default(),
        }
    }

    /// Commit IME text to the PTY exactly once.
    ///
    /// The terminal input handler calls this from `replace_text_in_range`; the
    /// keystroke path never routes printable text here, so a committed
    /// character cannot be delivered twice. IME commits are literal UTF-8
    /// text, not terminal paste sequences, so no bracketed paste is used.
    pub fn input_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        // Match ordinary typing: a committed character clears the old viewport
        // selection before the session scrolls to active output.
        self.clear_selection();
        self.picked_abs_line = None;
        self.session.send_raw(text.as_bytes().to_vec());
        self.reset_cursor_blink();
        cx.notify();
    }

    /// Show the in-progress IME composition at the terminal cursor.
    pub fn set_marked_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.marked_text = text;
        cx.notify();
    }

    /// Drop the in-progress IME composition.
    pub fn clear_marked_text(&mut self, cx: &mut Context<Self>) {
        if !self.marked_text.is_empty() {
            self.marked_text.clear();
            cx.notify();
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        if key_debug_enabled() {
            eprintln!(
                "KEYDBG down key={} held={} mods={:?} t={:?}",
                ks.key,
                event.is_held,
                ks.modifiers,
                std::time::Instant::now()
            );
        }
        if self
            .workspace_key_handler
            .as_ref()
            .is_some_and(|handler| handler(ks, window, cx))
        {
            cx.stop_propagation();
            return;
        }
        let ctrl = ks.modifiers.control;
        let shift = ks.modifiers.shift;
        let alt = ks.modifiers.alt;
        let super_key = ks.modifiers.platform;

        if self.find_open && self.find_focused {
            let old_query = self.find_query.clone();
            let len = self.find_query.len();
            self.find_cursor = self.find_cursor.min(len);
            self.find_anchor = self.find_anchor.min(len);
            while !self.find_query.is_char_boundary(self.find_cursor) {
                self.find_cursor -= 1;
            }
            while !self.find_query.is_char_boundary(self.find_anchor) {
                self.find_anchor -= 1;
            }
            let lo = self.find_cursor.min(self.find_anchor);
            let hi = self.find_cursor.max(self.find_anchor);
            let command = ctrl || super_key;
            let name = ks.key.to_ascii_lowercase();
            match name.as_str() {
                "escape" => {
                    self.find_open = false;
                    self.find_focused = false;
                    self.find_caret_active = false;
                    self.session.set_search(String::new());
                }
                "enter" | "return" => {
                    if self.snapshot.search.query.as_ref() == self.find_query
                        && !self.snapshot.search.pending
                    {
                        self.session.navigate_search(shift);
                    }
                }
                "a" if command => {
                    self.find_anchor = 0;
                    self.find_cursor = len;
                }
                "c" | "x" if command => {
                    if lo != hi {
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            self.find_query[lo..hi].to_owned(),
                        ));
                        if name == "x" {
                            self.find_query.replace_range(lo..hi, "");
                            self.find_cursor = lo;
                            self.find_anchor = lo;
                        }
                    }
                }
                "left" | "arrowleft" | "right" | "arrowright" | "home" | "end" => {
                    let cursor = self.find_cursor;
                    let next = match name.as_str() {
                        "home" => 0,
                        "end" => len,
                        "left" | "arrowleft" => {
                            if !shift && lo != hi {
                                lo
                            } else {
                                if command {
                                    term_ui::previous_word(&self.find_query, cursor)
                                } else {
                                    term_ui::previous_grapheme(&self.find_query, cursor)
                                }
                            }
                        }
                        _ => {
                            if !shift && lo != hi {
                                hi
                            } else {
                                if command {
                                    term_ui::next_word(&self.find_query, cursor)
                                } else {
                                    term_ui::next_grapheme(&self.find_query, cursor)
                                }
                            }
                        }
                    };
                    self.find_cursor = next;
                    if !shift {
                        self.find_anchor = next;
                    }
                }
                "backspace" | "delete" => {
                    let range = if lo != hi {
                        lo..hi
                    } else if name == "backspace" {
                        (if command {
                            term_ui::previous_word(&self.find_query, lo)
                        } else {
                            term_ui::previous_grapheme(&self.find_query, lo)
                        })..lo
                    } else {
                        lo..(if command {
                            term_ui::next_word(&self.find_query, lo)
                        } else {
                            term_ui::next_grapheme(&self.find_query, lo)
                        })
                    };
                    self.find_cursor = range.start;
                    self.find_anchor = range.start;
                    self.find_query.replace_range(range, "");
                }
                _ => {
                    let inserted = if command && name == "v" {
                        cx.read_from_clipboard().and_then(|v| v.text())
                    } else if !command && !alt {
                        ks.key_char.clone()
                    } else {
                        None
                    };
                    if let Some(inserted) = inserted {
                        let clean = inserted.lines().next().unwrap_or("");
                        self.insert_find_text(lo, hi, clean);
                    }
                }
            }
            if self.find_open && self.find_query != old_query {
                self.session.set_search(self.find_query.clone());
            }
            // Find-field activity (typing, delete, navigation, paste) surfaces
            // the find caret again. The terminal cursor keeps its own reset.
            self.reset_find_caret();
            self.reset_cursor_blink();
            cx.stop_propagation();
            cx.notify();
            return;
        }

        // Terminal clipboard & Find shortcuts
        if ctrl && shift && ks.key.eq_ignore_ascii_case("c") {
            let _ = self.copy_selection(cx);
            cx.stop_propagation();
            return;
        }
        if ctrl && shift && !alt && !super_key && ks.key.eq_ignore_ascii_case("l") {
            self.clear_selection();
            self.picked_abs_line = None;
            self.session.clear_scrollback();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if ctrl && shift && ks.key.eq_ignore_ascii_case("v") {
            self.paste_from_clipboard(cx);
            cx.stop_propagation();
            return;
        }
        if (ctrl || cfg!(target_os = "macos") && super_key)
            && !shift
            && !alt
            && ks.key.eq_ignore_ascii_case("f")
        {
            self.toggle_find(cx);
            cx.stop_propagation();
            return;
        }

        // Inline ghost suggestion: Right or Ctrl-E accepts the visible suffix.
        // Gate cheaply on the accept keys first, then on IME composition and on
        // the accepted revision so key-repeat and the pre-echo window cannot
        // re-send the same suffix.
        let is_accept_key =
            (!ctrl && !shift && !alt && !super_key && ks.key.eq_ignore_ascii_case("right"))
                || (ctrl && !shift && !alt && !super_key && ks.key.eq_ignore_ascii_case("e"));
        if is_accept_key
            && !event.is_held
            && self.marked_text.is_empty()
            && self.accepted_at_revision != Some(self.snapshot.revision)
        {
            let has_selection = self.all_selection.is_some()
                || !self.selection_abs_is_empty()
                || self
                    .selection_anchor
                    .zip(self.selection_head)
                    .is_some_and(|(a, b)| a != b);
            let ghost = prompt::compute_ghost(&self.snapshot, &self.history, self.ghost_enabled);
            if let Some(bytes) = prompt::accept_bytes(
                ghost.as_ref(),
                &ks.key,
                ctrl,
                shift,
                alt,
                super_key,
                has_selection,
                self.find_open,
                self.snapshot.prompt.at_prompt,
            ) {
                self.accepted_at_revision = Some(self.snapshot.revision);
                self.session.send_raw(bytes);
                self.reset_cursor_blink();
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }

        if shift && ks.key == "pageup" {
            self.session.scroll(ScrollCommand::Delta(-12));
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if shift && ks.key == "pagedown" {
            self.session.scroll(ScrollCommand::Delta(12));
            cx.stop_propagation();
            cx.notify();
            return;
        }

        // Only an unmodified Enter on a disconnected session requests a new
        // connection. ReadClosed can still write and Connecting must not restart.
        if self.session.runtime_state() == term_core::SessionRuntimeState::Disconnected
            && ks.key == "enter"
            && !ctrl
            && !shift
            && !alt
            && !super_key
        {
            if !event.is_held {
                self.session.reconnect();
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }

        let flags = self.key_flags();

        // On macOS and Windows a plain printable keystroke belongs to the
        // platform input handler, which commits it through
        // `replace_text_in_range`. Do not stop propagation here or the
        // platform fallback never sees it. Linux has no such fallback, so it
        // keeps encoding printable keys directly.
        #[cfg(not(target_os = "linux"))]
        if !window.has_pending_keystrokes() && render::input::defer_to_ime(ks, flags) {
            return;
        }

        self.reset_cursor_blink();
        self.clear_selection();

        // Option-as-Alt sends the meta chord for the base key. macOS hands over
        // the composed character (Option+b is "∫"), so reshape before encoding.
        #[cfg(target_os = "macos")]
        let reshaped = render::input::reshape_option_keystroke(ks, MACOS_OPTION_AS_ALT);
        #[cfg(target_os = "macos")]
        let ks = reshaped.as_ref().unwrap_or(ks);

        // Tab carries its shift state in the sequence itself; the legacy
        // encoder alone would turn Shift+Tab into a bare `\t`.
        let bytes = if ks.key == "tab" && !ctrl && !alt && !super_key {
            Some(render::input::tab_bytes(shift, flags))
        } else {
            render::input::keystroke_to_bytes(ks, flags)
        };
        if key_debug_enabled() {
            eprintln!(
                "KEYDBG enc key={} len={:?}",
                ks.key,
                bytes.as_ref().map(Vec::len)
            );
        }
        if let Some(bytes) = bytes {
            self.session.send_raw(bytes);
            // Every key we encode is ours alone: stop the platform fallback so
            // the native input context cannot insert a second copy.
            cx.stop_propagation();
        }
        cx.notify();
    }

    fn on_key_up(&mut self, event: &KeyUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        if key_debug_enabled() {
            eprintln!(
                "KEYDBG up key={} t={:?}",
                event.keystroke.key,
                std::time::Instant::now()
            );
        }
        let Some(mut input) = self.pressed_terminal_keys.remove(&event.keystroke.key) else {
            return;
        };
        let mods = event.keystroke.modifiers;
        input.modifiers = VtModifiers {
            shift: mods.shift,
            control: mods.control,
            alt: mods.alt,
            super_key: mods.platform,
        };
        input.action = VtKeyAction::Release;
        self.session.send_key(input);
    }

    fn release_pressed_terminal_keys(&mut self) {
        for (_, mut input) in self.pressed_terminal_keys.drain() {
            input.action = VtKeyAction::Release;
            input.modifiers = VtModifiers::default();
            self.session.send_key(input);
        }
    }

    fn render_gutter(
        &self,
        metrics: CellMetrics,
        picked_rows: Option<(usize, usize)>,
        selection_rows: Option<(usize, usize)>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let mode = self.gutter_mode;
        let view_entity = cx.entity();
        // Reserve enough width for the largest visible number, including long scrollback.
        let font_px = gutter_font_size_for(self.font_size_px);
        let digit_count = self
            .snapshot
            .gutter_line_numbers()
            .into_iter()
            .flatten()
            .max()
            .unwrap_or(0)
            .to_string()
            .len()
            .max(3);
        let char_width =
            (metrics.cell_w / px(1.0)) * (font_px / (metrics.font_size / px(1.0))) * 1.05;
        let number_width = digit_count as f32 * char_width;
        let time_width = 10.0 * char_width;
        let padding = GUTTER_PAD_LEFT + GUTTER_PAD_RIGHT + 1.0;
        let width_px = match mode {
            GutterMode::Hidden => 0.0,
            GutterMode::LineNumbers => (padding + number_width).ceil(),
            GutterMode::Timestamps => (padding + time_width).ceil(),
            GutterMode::DualTimeAndLine => (padding + time_width + 6.0 + number_width).ceil(),
        };

        div()
            .id(SharedString::from(format!(
                "alacritty-gutter-wrap-{}",
                self.tab_id
            )))
            .w(px(width_px))
            .h_full()
            .flex_shrink_0()
            .bg(to_hsla(scale_alpha(ui.terminal, self.background_alpha)))
            .border_r_1()
            .border_color(to_hsla(ui.line_soft))
            .overflow_hidden()
            .pt(px(TERMINAL_PAD_Y))
            .pb(px(TERMINAL_PAD_BOTTOM))
            .cursor_default()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    this.leave_find_input(cx);
                    this.reset_cursor_blink();
                    this.clear_selection();
                    if let Some(gb) = this.last_gutter_bounds {
                        let m = this.fallback_metrics();
                        let rel_y = ev.position.y - gb.origin.y;
                        if rel_y >= px(0.0) {
                            let r = (rel_y / m.cell_h).floor() as usize;
                            if r < usize::from(this.snapshot.size.rows) {
                                this.pick_viewport_row(r);
                            } else {
                                this.picked_abs_line = None;
                            }
                            cx.notify();
                        }
                    }
                }),
            )
            .child(TerminalGutterElement {
                view: view_entity,
                snapshot: Arc::clone(&self.snapshot),
                theme: self.theme.clone(),
                font_family: self.font_family.clone(),
                font_fallbacks: self.font_fallbacks.clone(),
                font_ligatures: self.font_ligatures,
                metrics,
                mode,
                picked_rows,
                selection_rows,
            })
    }

    fn handle_scroll_wheel(&mut self, ev: &ScrollEvent, cx: &mut Context<Self>) {
        // Default mouse wheel behavior is strictly vertical (up/down) only.
        // Trackpads report pixels, so convert to fractional rows and let
        // `wheel_accum` carry the remainder; scrolling one row at a time reads
        // as continuous instead of jumping three rows per tiny movement.
        let cell_h_px = (self.fallback_metrics().cell_h / px(1.0)).max(1.0);
        let raw_rows = match ev.delta {
            // A wheel notch is three rows by convention.
            ScrollDelta::Lines(pt) => -pt.y * 3.0,
            ScrollDelta::Pixels(pt) => -(pt.y / px(1.0)) / cell_h_px,
        };
        if raw_rows.abs() < 0.05 {
            return;
        }
        let steps = (raw_rows.abs().round() as usize).clamp(1, 5);
        let scroll_down = raw_rows > 0.0;

        match wheel_route(self.term_mode(), ev.modifiers.shift, !scroll_down) {
            // TUI mouse reporting (`htop`, `btop`, `vim`, `tmux`): send
            // SGR/X10 wheel buttons 64/65.
            WheelRoute::Report { base } => {
                let wheel_btn = if base == 64 {
                    VtMouseButton::WheelUp
                } else {
                    VtMouseButton::WheelDown
                };
                if let Some(mouse_in) = self.build_mouse_input(
                    ev.position,
                    VtMouseAction::Press,
                    Some(wheel_btn),
                    ev.modifiers,
                ) {
                    for _ in 0..steps {
                        self.session.send_mouse(mouse_in);
                    }
                }
            }
            // Alternate screen without mouse reporting (`top`, `less`,
            // `man`): send the arrow sequence the program expects.
            WheelRoute::Arrows { seq } => {
                let mut out = Vec::with_capacity(seq.len() * steps);
                for _ in 0..steps {
                    out.extend_from_slice(seq);
                }
                self.session.send_raw(out);
            }
            // Normal scrollback viewport.
            WheelRoute::Scrollback => {
                self.wheel_accum += raw_rows;
                // Round toward zero: positive deltas scroll down, negative up.
                let whole = self.wheel_accum.trunc();
                if whole == 0.0 {
                    return;
                }
                self.wheel_accum -= whole;
                let rows = (whole.abs() as isize).clamp(1, 30);
                let signed = if whole > 0.0 { rows } else { -rows };
                self.session.scroll(ScrollCommand::Delta(signed));
                cx.notify();
            }
        }
    }

    fn render_find_bar(
        &self,
        focus: term_ui::CaretFocus,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let hit_label = if self.find_query.is_empty() {
            String::new()
        } else if self.snapshot.search.query.as_ref() != self.find_query
            || self.snapshot.search.pending
        {
            i18n("Searching...").to_owned()
        } else if self.snapshot.search.failed {
            i18n("Search failed").to_owned()
        } else if self.snapshot.search.total == 0 {
            i18n("No matches").to_owned()
        } else {
            format!(
                "{}/{}",
                self.snapshot.search.selected.map_or(0, |i| i + 1),
                self.snapshot.search.total
            )
        };
        let query_display = if self.find_query.is_empty() && self.ime_preedit.is_empty() {
            i18n("Find").to_owned()
        } else {
            format!("{}{}", self.find_query, self.ime_preedit)
        };
        let cursor = self.find_cursor.min(self.find_query.len());
        let anchor = self.find_anchor.min(self.find_query.len());
        let preedit_len = self.ime_preedit.len();
        let displayed = format!(
            "{}{}{}",
            &self.find_query[..cursor],
            self.ime_preedit,
            &self.find_query[cursor..]
        );
        let caret_visible = self.find_caret_paintable(focus);
        let visible_content = if displayed.is_empty() {
            div().child(query_display)
        } else {
            let selection = (cursor != anchor).then(|| (cursor.min(anchor), cursor.max(anchor)));
            render_form_text(
                displayed.clone(),
                cursor + preedit_len,
                focus.visible_selection(self.find_open && self.find_focused, selection),
                caret_visible,
                to_hsla(ui.ink),
                to_hsla(ui.caret),
                to_hsla(ui.control_focus),
            )
        };
        let entity = cx.entity();
        let drag_entity = entity.clone();
        let up_entity = entity.clone();
        let input_focus = self.focus_handle.clone();
        let to_query_index = move |pos: usize| {
            if pos <= cursor {
                pos
            } else {
                pos.saturating_sub(preedit_len).max(cursor)
            }
        };
        let input = term_ui::create_scrolling_text_hitbox(
            "terminal-find-text",
            displayed,
            visible_content,
            false,
            self.find_viewport.clone(),
            Some(cursor + preedit_len),
            move |pos, ev, window, cx| {
                window.focus(&input_focus, cx);
                entity.update(cx, |this, cx| {
                    let pos = to_query_index(pos).min(this.find_query.len());
                    if !ev.modifiers.shift {
                        this.find_anchor = pos;
                    }
                    this.find_cursor = pos;
                    if ev.click_count >= 2 {
                        this.find_anchor = 0;
                        this.find_cursor = this.find_query.len();
                    }
                    this.find_dragging = ev.click_count < 2;
                    this.ime_preedit.clear();
                    // Clicking the find input focuses the find field and is an
                    // activity event: show the caret immediately.
                    this.find_focused = true;
                    this.find_caret_active = true;
                    this.reset_find_caret();
                    cx.notify();
                });
            },
            move |pos, cx| {
                drag_entity.update(cx, |this, cx| {
                    if this.find_dragging {
                        this.find_cursor = to_query_index(pos).min(this.find_query.len());
                        this.reset_find_caret();
                        cx.notify();
                    }
                });
            },
            move |cx| {
                up_entity.update(cx, |this, _| this.find_dragging = false);
            },
        );
        div()
            .occlude()
            .absolute()
            .top_0()
            .right(px(14.0))
            .h(px(40.0))
            .bg(to_hsla(ui.panel))
            .border_1()
            .border_color(to_hsla(ui.line))
            .px(px(7.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(2.0))
            .child(
                div().flex().items_center().gap(px(0.0)).child(
                    div()
                        .id("terminal-find-input")
                        .relative()
                        .cursor_text()
                        .child(ime::anchor(cx.entity(), self.focus_handle.clone()))
                        .w(px(250.0))
                        .h(px(26.0))
                        .px(px(6.0))
                        .bg(to_hsla(ui.control_bg))
                        .border_1()
                        .border_color(to_hsla(
                            if self.theme.mode == term_theme::MetroThemeMode::Dark && !focus.focused
                            {
                                ui.control_line
                            } else {
                                ui.control_focus
                            },
                        ))
                        .hover(|s| {
                            s.border_color(to_hsla(ui.control_focus))
                                .bg(to_hsla(ui.control_hover))
                        })
                        .flex()
                        .items_center()
                        .text_size(px(12.0))
                        .text_color(if self.find_query.is_empty() {
                            to_hsla(ui.muted)
                        } else {
                            to_hsla(ui.ink)
                        })
                        .child(input)
                        .when(
                            caret_visible
                                && self.find_query.is_empty()
                                && self.ime_preedit.is_empty(),
                            |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .left(px(6.0))
                                        .top(px(5.0))
                                        .w(px(FORM_CARET_WIDTH))
                                        .h(px(FORM_CARET_HEIGHT))
                                        .bg(to_hsla(ui.caret)),
                                )
                            },
                        )
                        .when(!hit_label.is_empty(), |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .right(px(5.0))
                                    .px(px(2.0))
                                    .bg(to_hsla(ui.control_bg))
                                    .text_size(px(11.0))
                                    .text_color(to_hsla(ui.muted))
                                    .child(hit_label),
                            )
                        }),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(with_metro_tooltip(
                        div()
                            .id("find-prev")
                            .w(px(24.0))
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(to_hsla(ui.hover)))
                            .active(|s| s.bg(to_hsla(ui.active)))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.snapshot.search.query.as_ref() == this.find_query
                                    && !this.snapshot.search.pending
                                {
                                    this.session.navigate_search(true);
                                    cx.notify();
                                }
                            }))
                            .child(create_icon(IconName::ArrowUp, 14.0, to_hsla(ui.muted))),
                        i18n("Previous match (Shift+Enter)"),
                        ui,
                    ))
                    .child(with_metro_tooltip(
                        div()
                            .id("find-next")
                            .w(px(24.0))
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(to_hsla(ui.hover)))
                            .active(|s| s.bg(to_hsla(ui.active)))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.snapshot.search.query.as_ref() == this.find_query
                                    && !this.snapshot.search.pending
                                {
                                    this.session.navigate_search(false);
                                    cx.notify();
                                }
                            }))
                            .child(create_icon(IconName::ArrowDown, 14.0, to_hsla(ui.muted))),
                        i18n("Next match (Enter)"),
                        ui,
                    ))
                    .child(with_metro_tooltip(
                        div()
                            .id("find-all")
                            .w(px(24.0))
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(if self.find_all {
                                to_hsla(ui.active)
                            } else {
                                gpui::transparent_black()
                            })
                            .hover(|s| s.bg(to_hsla(ui.active)))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.find_all = !this.find_all;
                                cx.notify();
                            }))
                            .child(create_icon(IconName::List, 14.0, to_hsla(ui.muted))),
                        i18n("Toggle highlighting all matches"),
                        ui,
                    ))
                    .child(with_metro_tooltip(
                        div()
                            .id("find-close")
                            .w(px(24.0))
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(to_hsla(ui.hover)))
                            .active(|s| s.bg(to_hsla(ui.active)))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.find_open = false;
                                this.find_focused = false;
                                this.find_caret_active = false;
                                this.session.set_search(String::new());
                                cx.notify();
                            }))
                            .child(create_icon(IconName::Close, 14.0, to_hsla(ui.muted))),
                        i18n("Close find bar (Esc)"),
                        ui,
                    )),
            )
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        register_bundled_terminal_fonts(cx);
        // Adopt the newest published frame before painting. The pump also does
        // this, but a saturated draw loop can starve that foreground task for
        // hundreds of milliseconds; syncing here keeps each frame current.
        self.sync_latest_snapshot();
        let focus = term_ui::CaretFocus::new(&self.focus_handle, window);
        if !self.keyboard_focus_listener_installed {
            cx.on_focus_in(&self.focus_handle, window, |this, _, _| {
                this.session.send_focus(true);
                // Regaining view focus while the find input was active is an
                // activity event: show its caret immediately.
                if this.find_focused && this.find_open {
                    this.find_caret_active = true;
                    this.reset_find_caret();
                }
            })
            .detach();
            cx.on_blur(&self.focus_handle, window, |this, _, _| {
                this.release_pressed_terminal_keys();
                this.session.send_focus(false);
                this.find_caret_active = false;
            })
            .detach();
            cx.observe_window_activation(window, |this, window, cx| {
                let active = this.find_focused
                    && this.focus_handle.is_focused(window)
                    && window.is_window_active();
                let was_active = this.find_caret_active;
                this.find_caret_active = active;
                // Reactivation restores a visible caret immediately instead of
                // waiting for the next global blink tick.
                if active && !was_active && this.find_open {
                    this.reset_find_caret();
                    cx.notify();
                }
            })
            .detach();
            self.keyboard_focus_listener_installed = true;
        }
        let metrics = self.resolve_and_measure_metrics(window);
        let ui = self.theme.ui;
        let view_entity = cx.entity();
        let mouse_reporting = self.snapshot.modes.mouse_reporting;
        let picked_rows = self.picked_viewport_rows();
        // Rows touched by an active text selection, normalized top-to-bottom.
        let selection_rows = self
            .visible_selection()
            .map(|((_, ar), (_, br))| (usize::from(ar.min(br)), usize::from(ar.max(br))));
        // `render_frame` reads this cache while building overlays; refresh it
        // here because only `render` has `&mut self`.
        if self.highlight_keywords {
            let visible_ids: HashSet<_> = self.snapshot.rows.iter().map(|r| r.row_id).collect();
            self.keyword_cache.retain(|id, _| visible_ids.contains(id));
            let mode = self.theme.mode;
            let rows = Arc::clone(&self.snapshot.rows);
            for row in rows.iter() {
                let entry = self.keyword_cache.entry(row.row_id).or_insert_with(|| {
                    (
                        row.content_hash,
                        mode,
                        Arc::from(highlight::colored_runs(row, mode)),
                    )
                });
                if entry.0 != row.content_hash || entry.1 != mode {
                    *entry = (
                        row.content_hash,
                        mode,
                        Arc::from(highlight::colored_runs(row, mode)),
                    );
                }
            }
        } else if !self.keyword_cache.is_empty() {
            self.keyword_cache.clear();
        }
        let visible_image_ids: HashSet<_> = self
            .snapshot
            .images
            .iter()
            .map(|i| i.pixels.generation)
            .collect();
        let stale: Vec<_> = self
            .image_cache
            .keys()
            .filter(|id| !visible_image_ids.contains(id))
            .copied()
            .collect();
        for id in stale {
            if let Some(image) = self.image_cache.remove(&id) {
                cx.drop_image(image, Some(window));
            }
        }
        // Upload any image the cache does not hold yet. GPUI's atlas uses
        // linear filtering; without a replicated border, scaling a 1px Kitty
        // image blends it with transparent neighboring atlas texels. Pad every
        // edge before uploading — a ring wide enough that the sampler's
        // half-texel bleed (or a backend tile/padding misalignment of a couple
        // of texels) can only touch a copy of the image's own edge, never the
        // atlas gutter, which would grey out the edge row and column.
        let upload = |pixels: &term_vt::media::VtImagePixels| {
            let (padded_w, padded_h, padded) = render::image::pad_bgra_for_atlas(
                pixels.width,
                pixels.height,
                &pixels.bgra,
                render::image::ATLAS_PADDING_RING,
            )?;
            let buffer = image::RgbaImage::from_raw(padded_w, padded_h, padded)?;
            Some(Arc::new(gpui::RenderImage::new(vec![image::Frame::new(
                buffer,
            )])))
        };
        for image in self.snapshot.images.iter() {
            let id = image.pixels.generation;
            if self.image_cache.contains_key(&id) {
                continue;
            }
            if let Some(texture) = upload(&image.pixels) {
                self.image_cache.insert(id, texture);
            }
        }
        let sb = self.snapshot.scrollbar;
        let show_scrollbar =
            !self.snapshot.modes.alternate_screen && sb.total_rows > sb.viewport_rows;
        let sb_thumb_col = if self.sb_dragging.is_some() {
            to_hsla(ui.sb_thumb_active)
        } else if self.sb_hovered {
            to_hsla(ui.sb_thumb_hover)
        } else {
            to_hsla(ui.sb_thumb)
        };
        let sb_vp_h = self.last_bounds.map_or(480.0, |b| {
            b.size.height / px(1.0) + TERMINAL_PAD_Y + TERMINAL_PAD_BOTTOM
        });
        let eff_offset = self
            .sb_dragging
            .map_or(sb.offset, |(_, _, cur_row)| cur_row);
        let (sb_top_px, sb_thumb_h) = if show_scrollbar {
            scrollbar_thumb_geometry(sb_vp_h, sb.total_rows, sb.viewport_rows, eff_offset)
                .unwrap_or((0.0, 0.0))
        } else {
            (0.0, 0.0)
        };

        div()
            .id(self.element_id.clone())
            .track_focus(&self.focus_handle)
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus_handle, cx);
            }))
            .key_context("TerminalView")
            .on_key_down(cx.listener(Self::on_key_down))
            .on_key_up(cx.listener(Self::on_key_up))
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                this.handle_scroll_wheel(ev, cx);
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(to_hsla(scale_alpha(ui.terminal, self.background_alpha)))
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .flex()
                    .flex_row()
                    .when(self.gutter_mode != GutterMode::Hidden, |el| {
                        el.child(self.render_gutter(
                            metrics,
                            picked_rows,
                            selection_rows,
                            cx,
                        ))
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "alacritty-canvas-wrap-{}",
                                self.tab_id
                            )))
                            .relative()
                            .flex_1()
                            .h_full()
                            .pl(px(TERMINAL_PAD_X))
                            .pr(px(if show_scrollbar {
                                TERMINAL_PAD_X + 4.0
                            } else {
                                TERMINAL_PAD_X
                            }))
                            .pt(px(TERMINAL_PAD_Y))
                            .pb(px(TERMINAL_PAD_BOTTOM))
                            .when(mouse_reporting, |el| el.cursor_default())
                            .when(!mouse_reporting, |el| el.cursor_text())
                            .when(self.hovered_link.is_some(), |el| el.cursor_pointer())
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                if !hovered {
                                    this.clear_hovered_link(cx);
                                }
                            }))
                            .when_some(self.hovered_link.as_ref(), |el, link| {
                                with_metro_tooltip(el, link.url.clone(), &ui)
                            })
                            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                                let windows_local = cfg!(windows)
                                    && this.session.profile.transport == term_core::TransportKind::Local;
                                match path_drop::format_paths(paths.paths(), windows_local) {
                                    Ok(text) if this.session.is_alive() => {
                                        this.reset_cursor_blink();
                                        this.session.send_paste(text);
                                        window.focus(&this.focus_handle, cx);
                                        this.leave_find_input(cx);
                                        cx.notify();
                                    }
                                    Ok(_) => {
                                        drop(window.prompt(gpui::PromptLevel::Warning, i18n("File paths were not sent"), Some(i18n("The terminal session is disconnected.")), &[i18n("OK")], cx));
                                    }
                                    Err(_) => {
                                        drop(window.prompt(gpui::PromptLevel::Warning, i18n("File paths were not sent"), Some(i18n("Use at most 250 absolute UTF-8 paths without control characters; the total must fit within 64 KiB. Windows shell metacharacters are not supported.")), &[i18n("OK")], cx));
                                    }
                                }
                            }))
                            .child(render::element::TerminalElement::new(view_entity))
                            .when(show_scrollbar, |el| {
                                el.child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "alacritty-sb-track-{}",
                                            self.tab_id
                                        )))
                                        .occlude()
                                        .absolute()
                                        .top_0()
                                        .right_0()
                                        .bottom_0()
                                        .w(px(10.0))
                                        .cursor_default()
                                        .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                                            cx.stop_propagation();
                                            this.handle_scroll_wheel(ev, cx);
                                        }))
                                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                            if this.sb_hovered != *hovered {
                                                this.sb_hovered = *hovered;
                                                cx.notify();
                                            }
                                        }))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                                cx.stop_propagation();
                                                this.is_selecting = false;
                                                this.mouse_down_pos = None;
                                                let Some(bounds) = this.last_bounds else {
                                                    return;
                                                };
                                                let vp_top =
                                                    bounds.origin.y / px(1.0) - TERMINAL_PAD_Y;
                                                let rel_y = (ev.position.y / px(1.0)) - vp_top;
                                                if rel_y >= sb_top_px
                                                    && rel_y <= sb_top_px + sb_thumb_h
                                                {
                                                    let cur_off = this.snapshot.scrollbar.offset;
                                                    this.sb_dragging = Some((
                                                        ev.position.y / px(1.0),
                                                        cur_off,
                                                        cur_off,
                                                    ));
                                                } else {
                                                    let sb_now = this.snapshot.scrollbar;
                                                    let max_off = sb_now
                                                        .total_rows
                                                        .saturating_sub(sb_now.viewport_rows);
                                                    let vp_h = bounds.size.height / px(1.0)
                                                        + TERMINAL_PAD_Y
                                                        + TERMINAL_PAD_BOTTOM;
                                                    let track_h = (vp_h - 4.0).max(24.0);
                                                    let click_frac =
                                                        ((rel_y - 2.0 - sb_thumb_h * 0.5)
                                                            / (track_h - sb_thumb_h).max(1.0))
                                                        .clamp(0.0, 1.0);
                                                    let target_row = (click_frac * (max_off as f32))
                                                        .round()
                                                        as usize;
                                                    this.session
                                                        .scroll(ScrollCommand::Row(target_row));
                                                    this.sb_dragging = Some((
                                                        ev.position.y / px(1.0),
                                                        target_row,
                                                        target_row,
                                                    ));
                                                }
                                                cx.notify();
                                            }),
                                        )
                                        .child(
                                            div()
                                                .absolute()
                                                .top(px(sb_top_px))
                                                .left(px(2.0))
                                                .w(px(6.0))
                                                .h(px(sb_thumb_h))
                                                .bg(sb_thumb_col),
                                        ),
                                )
                            }),
                    ),
            )
            .when(self.find_open, |el| {
                el.child(self.render_find_bar(focus, cx))
            })
    }
}

/// Custom GPUI `Element` rendering the `[HH:MM:SS] + line_number` gutter using the exact same
/// `cell_h` row coordinates, monospace font, and `ShapedLine::paint` vertical centering as `TerminalCanvasElement`.
struct TerminalGutterElement {
    view: Entity<TerminalView>,
    snapshot: Arc<TerminalSnapshot>,
    theme: MetroTheme,
    font_family: SharedString,
    font_fallbacks: Option<FontFallbacks>,
    font_ligatures: bool,
    metrics: CellMetrics,
    mode: GutterMode,
    picked_rows: Option<(usize, usize)>,
    /// Viewport row range touched by a text selection, so the date/line-number
    /// column highlights together with the selected terminal cells.
    selection_rows: Option<(usize, usize)>,
}

struct GutterPrepaintState {
    band_quad: Option<PaintQuad>,
    selection_quad: Option<PaintQuad>,
    shaped_lines: Vec<(Point<Pixels>, gpui::ShapedLine)>,
}

impl Element for TerminalGutterElement {
    type RequestLayoutState = ();
    type PrepaintState = GutterPrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = relative(1.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let view = self.view.clone();
        window.on_next_frame(move |_window, cx| {
            view.update(cx, |this, _cx| {
                this.last_gutter_bounds = Some(bounds);
            });
        });

        let ui = &self.theme.ui;
        let rows = self.snapshot.size.rows as usize;
        let cursor_row = usize::from(self.snapshot.cursor.row);
        let cursor_start_row = if self.snapshot.modes.alternate_screen {
            cursor_row
        } else {
            TerminalView::logical_line_span(&self.snapshot, cursor_row)
                .map_or(cursor_row, |(start, _)| start)
        };
        let gutter_nums = self.snapshot.gutter_line_numbers();

        let active_color = to_hsla(ui.gutter_current);
        let picked_color = to_hsla(ui.gutter_picked);
        let time_color = to_hsla(ui.gutter_time_ink);
        let line_color = to_hsla(ui.gutter_ink);

        let scale = self.metrics.scale_factor.max(0.25);
        let origin_y = px(((bounds.origin.y / px(1.0)) * scale).round() / scale);

        let band_quad = self.picked_rows.map(|(p_start, p_count)| {
            let band_y = origin_y + self.metrics.cell_h * (p_start as f32);
            let band_h = self.metrics.cell_h * (p_count as f32);
            fill(
                pixel_snap_bounds(
                    Bounds::new(
                        point(bounds.origin.x, band_y),
                        size(bounds.size.width, band_h),
                    ),
                    scale,
                ),
                to_hsla(ui.terminal_line_highlight),
            )
        });

        // Highlight the date/line-number column for the rows a text selection
        // touches, so the selection reads as one band with the terminal cells.
        let selection_quad = self.selection_rows.and_then(|(r0, r1)| {
            // `selection_rows` is normalized top-to-bottom by `render`.
            let last = usize::from(self.snapshot.size.rows).checked_sub(1)?;
            let start = r0.min(last);
            let end = r1.min(last);
            let band_y = origin_y + self.metrics.cell_h * (start as f32);
            let band_h = self.metrics.cell_h * ((end - start + 1) as f32);
            Some(fill(
                pixel_snap_bounds(
                    Bounds::new(
                        point(bounds.origin.x, band_y),
                        size(bounds.size.width, band_h),
                    ),
                    scale,
                ),
                to_hsla(self.theme.terminal.selection_bg),
            ))
        });

        let gutter_font_size = px(gutter_font_size_for(self.metrics.font_size / px(1.0)));
        let base_font = Font {
            family: self.font_family.clone(),
            features: terminal_font_features(self.font_ligatures),
            fallbacks: self.font_fallbacks.clone(),
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        };

        let mut shaped_lines = Vec::with_capacity(rows * 2);

        let last_active = self.snapshot.last_written_viewport_row();
        for (r, maybe_line_num) in gutter_nums.into_iter().enumerate().take(rows) {
            if last_active.is_none_or(|last| r > last) {
                break;
            }
            let y = origin_y + self.metrics.cell_h * (r as f32);
            if y >= origin_y + bounds.size.height {
                break;
            }
            let is_cur = self.snapshot.cursor.visible && r == cursor_start_row;
            let is_picked = self
                .picked_rows
                .is_some_and(|(p_start, p_count)| p_start <= r && r < p_start + p_count);
            let row_time_col = if is_cur {
                active_color
            } else if is_picked {
                picked_color
            } else {
                time_color
            };
            let row_num_col = if is_cur {
                active_color
            } else if is_picked {
                picked_color
            } else {
                line_color
            };

            // Timestamps belong to physical output rows, including soft-wrap continuations.
            // Line numbers belong only to logical line starts; do not couple the two.
            if matches!(
                self.mode,
                GutterMode::DualTimeAndLine | GutterMode::Timestamps
            ) {
                let ts = self
                    .snapshot
                    .rows
                    .get(r)
                    .map(|row| row.timestamp_hms.as_ref())
                    .unwrap_or("--:--:--");
                let text = format!("[{ts}]");
                let run = TextRun {
                    len: text.len(),
                    font: base_font.clone(),
                    color: row_time_col,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = window.text_system().shape_line(
                    SharedString::from(text),
                    gutter_font_size,
                    &[run],
                    None,
                );
                let text_y = aligned_run_position_y(
                    y,
                    self.metrics.primary_ascent,
                    self.metrics.primary_descent,
                    shaped.ascent,
                    shaped.descent,
                );
                shaped_lines.push((point(bounds.origin.x + px(GUTTER_PAD_LEFT), text_y), shaped));
            }
            if let Some(line_num) = maybe_line_num.filter(|_| {
                matches!(
                    self.mode,
                    GutterMode::DualTimeAndLine | GutterMode::LineNumbers
                )
            }) {
                let text = line_num.to_string();
                let run = TextRun {
                    len: text.len(),
                    font: base_font.clone(),
                    color: row_num_col,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = window.text_system().shape_line(
                    SharedString::from(text),
                    gutter_font_size,
                    &[run],
                    None,
                );
                let text_x =
                    (bounds.origin.x + bounds.size.width - px(GUTTER_PAD_RIGHT) - shaped.width)
                        .max(bounds.origin.x + px(4.0));
                let text_y = aligned_run_position_y(
                    y,
                    self.metrics.primary_ascent,
                    self.metrics.primary_descent,
                    shaped.ascent,
                    shaped.descent,
                );
                shaped_lines.push((point(text_x, text_y), shaped));
            }
        }

        GutterPrepaintState {
            band_quad,
            selection_quad,
            shaped_lines,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(quad) = prepaint.selection_quad.take() {
            window.paint_quad(quad);
        }
        if let Some(quad) = prepaint.band_quad.take() {
            window.paint_quad(quad);
        }
        for (origin, line) in &prepaint.shaped_lines {
            let _ = line.paint(
                *origin,
                self.metrics.cell_h,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }
}

/// Scales a color's alpha by a 0..=255 factor without exceeding the source alpha.
fn scale_alpha(color: ColorRgba, alpha: u8) -> ColorRgba {
    color.with_alpha((u16::from(color.a) * u16::from(alpha) / 255).min(255) as u8)
}

#[cfg(test)]
mod view_tests {
    use super::*;
    use term_theme::{KeywordKind, MetroThemeMode, TerminalScheme};
    use term_vt::{TerminalEmulator, TerminalGridSize};

    fn finish_search(emu: &mut TerminalEmulator) -> Arc<TerminalSnapshot> {
        emu.advance_search(true);
        for _ in 0..1000 {
            let snap = emu.snapshot(true).expect("snapshot");
            if !snap.search.pending {
                return snap;
            }
            emu.advance_search(false);
        }
        panic!("search failed to complete");
    }

    #[test]
    fn capture_step_models_prompt_transitions() {
        // 提交：true -> false，把上一帧的输入行记为待落库命令
        assert_eq!(
            capture_step(true, false, Some("git status")),
            Capture::SeedPending("git status".into())
        );
        // 结束：false -> true，触发落库（命令+cwd+exit 由 observe_prompt 用 pending_cmd 组合）
        assert_eq!(capture_step(false, true, Some("ignored")), Capture::End);
        // 无跃迁
        assert_eq!(capture_step(true, true, Some("x")), Capture::None);
    }

    #[test]
    fn clip_abs_selection_maps_scrollback_rows_to_the_viewport() {
        // Viewport shows absolute rows 10..=12, 5 columns wide.
        assert_eq!(
            clip_abs_selection((1, 10, 3, 12), 10, 3, 5),
            Some(((1, 0), (3, 2)))
        );
        // Starting above the viewport clips to full-width from the top row.
        assert_eq!(
            clip_abs_selection((2, 5, 3, 11), 10, 3, 5),
            Some(((0, 0), (3, 1)))
        );
        // Ending below the viewport clips to full-width at the bottom row.
        assert_eq!(
            clip_abs_selection((2, 11, 3, 20), 10, 3, 5),
            Some(((2, 1), (4, 2)))
        );
        // Entirely above / below, and empty selections, are not visible.
        assert_eq!(clip_abs_selection((0, 0, 4, 4), 10, 3, 5), None);
        assert_eq!(clip_abs_selection((0, 20, 4, 30), 10, 3, 5), None);
        assert_eq!(clip_abs_selection((2, 11, 2, 11), 10, 3, 5), None);
        // Reversed endpoints normalize the same way.
        assert_eq!(
            clip_abs_selection((3, 12, 1, 10), 10, 3, 5),
            Some(((1, 0), (3, 2)))
        );
    }

    #[test]
    fn render_frame_builds_overlays_from_the_snapshot() {
        let grid = TerminalGridSize {
            cols: 12,
            rows: 3,
            cell_width_px: 8,
            cell_height_px: 18,
        };
        let mut emu = TerminalEmulator::new(grid, TerminalScheme::dark(), 64).expect("emulator");
        emu.feed_bytes(b"ERROR foo\r\nbar ERROR\r\n");
        emu.set_search("ERROR").expect("search");
        let snap = finish_search(&mut emu);

        let keyword_runs: Vec<Arc<[VtStyleRun]>> = snap
            .rows
            .iter()
            .map(|row| Arc::from(highlight::colored_runs(row, MetroThemeMode::Dark)))
            .collect();
        let overlays = build_row_overlays(
            3,
            12,
            &snap,
            Some(((2, 0), (5, 0))),
            &[],
            &snap.search,
            true,
            true,
            "ERROR",
            None,
            true,
            &keyword_runs,
            MetroThemeMode::Dark,
        );

        assert_eq!(overlays.len(), 3, "one overlay per viewport row");
        assert!(overlays[0].selected.get(2).copied().unwrap_or(false));
        assert!(overlays[0].selected.get(5).copied().unwrap_or(false));
        assert!(!overlays[0].selected.get(6).copied().unwrap_or(false));
        assert!(!overlays[1].selected.first().copied().unwrap_or(false));

        let error = to_hsla(MetroThemeMode::Dark.keyword_color(KeywordKind::Error));
        assert_eq!(
            overlays[0].keyword_fg.first().copied().flatten(),
            Some(error),
            "the ERROR keyword is recoloured"
        );
        assert_eq!(
            overlays[0].keyword_fg.get(4).copied().flatten(),
            Some(error)
        );
        assert_eq!(
            overlays[0].keyword_fg.get(6).copied().flatten(),
            None,
            "non-keyword columns keep the cell colour"
        );

        let hit_rows = overlays
            .iter()
            .filter(|row| row.match_hit.iter().any(|hit| *hit))
            .count();
        assert_eq!(hit_rows, 2, "find-all marks both visible matches");
        let current_row = overlays
            .iter()
            .position(|row| row.match_current.iter().any(|hit| *hit))
            .expect("the selected match is marked current");
        assert!(
            overlays[current_row].match_hit.iter().any(|hit| *hit),
            "the current match is also a visible hit"
        );
    }

    #[test]
    fn render_frame_overlays_honor_find_keyword_and_hover_gating() {
        let grid = TerminalGridSize {
            cols: 12,
            rows: 3,
            cell_width_px: 8,
            cell_height_px: 18,
        };
        let mut emu = TerminalEmulator::new(grid, TerminalScheme::dark(), 64).expect("emulator");
        emu.feed_bytes(b"ERROR foo\r\nbar ERROR\r\n");
        emu.set_search("ERROR").expect("search");
        let snap = finish_search(&mut emu);
        let keyword_runs: Vec<Arc<[VtStyleRun]>> = snap
            .rows
            .iter()
            .map(|row| Arc::from(highlight::colored_runs(row, MetroThemeMode::Dark)))
            .collect();
        let link = VtLink {
            url: "https://example.test".into(),
            spans: vec![VtSearchMatch {
                row: 0,
                start_col: 0,
                end_col: 5,
            }],
        };

        // Closed find bar and keyword highlighting disabled: neither search nor
        // keyword overlays may leak in, while the hovered link still marks its
        // columns.
        let overlays = build_row_overlays(
            3,
            12,
            &snap,
            None,
            &[],
            &snap.search,
            false,
            false,
            "ERROR",
            Some(&link),
            false,
            &keyword_runs,
            MetroThemeMode::Dark,
        );
        assert!(
            overlays
                .iter()
                .all(|row| row.match_hit.is_empty() && row.match_current.is_empty()),
            "a closed find bar paints no search marks"
        );
        assert!(
            overlays.iter().all(|row| row.keyword_fg.is_empty()),
            "disabled keyword highlighting paints no keyword overlay"
        );
        assert_eq!(overlays[0].link_hover.len(), 12);
        assert!(overlays[0].link_hover[..5].iter().all(|hit| *hit));
        assert!(!overlays[0].link_hover[5]);

        // Find open with find-all off paints only the active match.
        let current_only = build_row_overlays(
            3,
            12,
            &snap,
            None,
            &[],
            &snap.search,
            true,
            false,
            "ERROR",
            None,
            false,
            &keyword_runs,
            MetroThemeMode::Dark,
        );
        assert!(
            current_only
                .iter()
                .any(|row| row.match_current.iter().any(|hit| *hit)),
            "the selected match is still current"
        );
        assert!(
            current_only.iter().all(|row| row.match_hit.is_empty()),
            "find-all off paints no plain hit wash"
        );
    }

    #[test]
    fn render_frame_marks_other_occurrences_of_the_selection() {
        let grid = TerminalGridSize {
            cols: 12,
            rows: 3,
            cell_width_px: 8,
            cell_height_px: 18,
        };
        let mut emu = TerminalEmulator::new(grid, TerminalScheme::dark(), 64).expect("emulator");
        emu.feed_bytes(b"ERROR foo\r\nbar ERROR\r\n");
        let snap = emu.snapshot(true).expect("snapshot");

        let selection = ((0, 0), (4, 0));
        let matches = snap.other_selection_matches("ERROR", selection.0, selection.1);
        assert_eq!(matches.len(), 1, "only the other row's ERROR matches");
        let overlays = build_row_overlays(
            3,
            12,
            &snap,
            Some(selection),
            &matches,
            &snap.search,
            false,
            false,
            "",
            None,
            false,
            &[],
            MetroThemeMode::Dark,
        );

        assert!(overlays[0].selected[0]);
        assert!(overlays[0].selected[4]);
        assert!(
            !overlays[0].selection_match.iter().any(|hit| *hit),
            "the selected span is not also marked as another occurrence"
        );
        assert!(overlays[1].selection_match[4]);
        assert!(overlays[1].selection_match[8]);
        assert!(!overlays[1].selection_match[9]);
        assert!(!overlays[1].selected.iter().any(|hit| *hit));
    }

    #[test]
    fn frame_and_gutter_share_the_resolved_cell_metrics() {
        let measured = CellMetrics::fallback(18.0);
        let frame = frame_metrics(Some(measured), 9.0);
        assert_eq!(frame.cell_h, measured.cell_h);
        assert_eq!(frame.cell_w, measured.cell_w);
        assert_eq!(
            gutter_font_size_for(measured.font_size / px(1.0)),
            17.0,
            "the gutter derives its size from the same measured metrics"
        );

        let fallback = frame_metrics(None, 9.0);
        assert_eq!(fallback.cell_h, CellMetrics::fallback(9.0).cell_h);
        assert_eq!(fallback.font_size, CellMetrics::fallback(9.0).font_size);
    }

    #[test]
    fn logical_line_span_resolves_written_and_wrapped_rows_and_ignores_blank_rows() {
        let grid = TerminalGridSize {
            cols: 12,
            rows: 8,
            cell_width_px: 8,
            cell_height_px: 18,
        };
        let mut emu =
            TerminalEmulator::new(grid, TerminalScheme::dark(), 64).expect("alacritty emulator");
        emu.feed_bytes(b"hello\r\n");
        emu.feed_bytes(b"0123456789ABCDEF\r\n");
        emu.feed_bytes(b"> ");
        let snap = emu.snapshot(true).expect("snapshot");

        // Row 0 ("hello") -> single row (0, 1)
        assert_eq!(TerminalView::logical_line_span(&snap, 0), Some((0, 1)));
        // Rows 1 & 2 ("0123456789AB" + wrapped "CDEF") -> both map to logical span (1, 2)
        assert_eq!(TerminalView::logical_line_span(&snap, 1), Some((1, 2)));
        assert_eq!(TerminalView::logical_line_span(&snap, 2), Some((1, 2)));
        // Row 3 (current prompt "> ") -> single row (3, 1)
        assert_eq!(TerminalView::logical_line_span(&snap, 3), Some((3, 1)));
        // Row 6 (blank unwritten space below prompt) -> None
        assert_eq!(TerminalView::logical_line_span(&snap, 6), None);
    }

    #[test]
    fn gutter_font_size_is_strictly_one_unit_smaller_than_terminal_font() {
        assert!((gutter_font_size_for(14.0) - 13.0).abs() < f32::EPSILON);
        assert!((gutter_font_size_for(16.0) - 15.0).abs() < f32::EPSILON);
        assert!((gutter_font_size_for(12.0) - 11.0).abs() < f32::EPSILON);
    }

    #[test]
    fn scrollbar_drag_row_maps_thumb_travel_linearly_and_clamps_bounds() {
        // total_rows = 240, viewport_rows = 40 -> max_off = 200
        // viewport_h_px = 484.0 -> track_h = 480.0, thumb_h = 80.0 -> travel = 400.0
        assert_eq!(
            compute_scrollbar_drag_row(300.0, 300.0, 200, 484.0, 240, 40),
            200
        );
        // Dragging up by half travel (-200px) moves from 200 -> 100
        assert_eq!(
            compute_scrollbar_drag_row(300.0, 100.0, 200, 484.0, 240, 40),
            100
        );
        // Dragging past top clamps to 0
        assert_eq!(
            compute_scrollbar_drag_row(300.0, -500.0, 200, 484.0, 240, 40),
            0
        );
        // Dragging past bottom clamps to max_off (200)
        assert_eq!(
            compute_scrollbar_drag_row(100.0, 900.0, 50, 484.0, 240, 40),
            200
        );
    }

    #[test]
    fn scrollbar_thumb_hit_and_drag() {
        // viewport 484px, total 240 rows, viewport 40 rows:
        // track = 480, thumb = 80, travel = 400, max_off = 200.
        let (top, height) = scrollbar_thumb_geometry(484.0, 240, 40, 0).expect("a thumb");
        assert_eq!((top, height), (2.0, 80.0));
        // A press at y = 42 is inside the thumb [2, 82): it grabs rather than
        // jumping to a row. Dragging it to the track midpoint (+200px, half
        // the travel) moves halfway through the 200-row scroll range.
        let press_y = 42.0;
        assert!(press_y >= top && press_y <= top + height);
        assert_eq!(
            compute_scrollbar_drag_row(press_y, press_y + 200.0, 0, 484.0, 240, 40),
            100
        );
        // At max offset the thumb is pinned to the bottom of the track.
        let (top, height) = scrollbar_thumb_geometry(484.0, 240, 40, 200).expect("a thumb");
        assert_eq!(top, 402.0);
        assert_eq!(top + height, 482.0);
        // Nothing scrolls when every row fits, so there is no thumb to hit.
        assert!(scrollbar_thumb_geometry(484.0, 40, 40, 0).is_none());
    }

    #[test]
    fn link_hit_test_maps_hover_position_to_the_link_column() {
        let grid = TerminalGridSize {
            cols: 40,
            rows: 4,
            cell_width_px: 8,
            cell_height_px: 18,
        };
        let mut emu =
            TerminalEmulator::new(grid, TerminalScheme::dark(), 64).expect("alacritty emulator");
        emu.feed_bytes(b"see https://example.test/abc now");
        let snap = emu.snapshot(true).expect("snapshot");
        let metrics = CellMetrics::fallback(12.0);
        let bounds = Bounds::new(
            point(px(10.0), px(20.0)),
            size(metrics.cell_w * 40.0, metrics.cell_h * 4.0),
        );
        let at = |col: f32| {
            point(
                bounds.origin.x + metrics.cell_w * (col + 0.5),
                bounds.origin.y + metrics.cell_h * 0.5,
            )
        };

        // "https://example.test/abc" occupies columns 4..28.
        assert_eq!(
            link_at_position(&snap, bounds, metrics, at(5.0)).map(|link| link.url),
            Some("https://example.test/abc".to_owned())
        );
        // Column 1 is the word "see", outside the link.
        assert!(link_at_position(&snap, bounds, metrics, at(1.0)).is_none());
        // Outside the grid bounds nothing is hit, even over a link column.
        let outside = point(
            bounds.origin.x - px(1.0),
            bounds.origin.y + metrics.cell_h * 0.5,
        );
        assert!(link_at_position(&snap, bounds, metrics, outside).is_none());
    }

    #[test]
    fn wheel_route_matches_mode() {
        use alacritty_terminal::term::TermMode;
        assert_eq!(
            wheel_route(TermMode::MOUSE_MODE, false, true),
            WheelRoute::Report { base: 64 }
        );
        assert_eq!(
            wheel_route(
                TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL,
                false,
                false
            ),
            WheelRoute::Arrows { seq: b"\x1b[B" }
        );
        assert_eq!(
            wheel_route(TermMode::empty(), false, true),
            WheelRoute::Scrollback
        );
        assert_eq!(
            wheel_route(TermMode::MOUSE_MODE, true, true),
            WheelRoute::Scrollback
        );
    }

    #[test]
    fn shift_overrides_reporting() {
        assert!(!should_show_context_menu(true, false));
        assert!(should_show_context_menu(true, true));
        assert!(should_show_context_menu(false, false));
    }
}
