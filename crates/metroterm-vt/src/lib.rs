//! Transport-independent terminal snapshots and Alacritty-backed engine.

pub mod alacritty;
mod highlights;
mod links;
pub mod media;
mod recent;
mod search_view;
pub use alacritty::{EventProxy, TerminalEmulator, event_channel};
pub use highlights::{KeywordKind, KeywordMatch};
pub use links::{VtLink, safe_web_url};
pub use recent::RecentText;
pub use search_view::VtSearchState;

/// Shared handle to the Alacritty terminal state used for cross-thread reads.
pub type SharedTerm =
    Arc<alacritty_terminal::sync::FairMutex<alacritty_terminal::term::Term<EventProxy>>>;

use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use bitflags::bitflags;
use metroterm_theme::ColorRgba;

#[cfg(test)]
use metroterm_theme::TerminalScheme;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum VtEngineError {
    #[error("operation is not yet supported by the terminal backend")]
    UnsupportedOperation,
    #[error("invalid terminal dimensions: {cols}x{rows}")]
    InvalidDimensions { cols: u16, rows: u16 },
    #[error("viewport row is outside the terminal screen")]
    InvalidViewportRow,
    #[error("invalid terminal search query")]
    InvalidSearch,
    #[error("selection is outside the terminal viewport")]
    InvalidSelection,
    #[error("input is not yet supported by the Alacritty backend")]
    UnsupportedAlacrittyInput,
    #[error("invalid recent text request")]
    InvalidRecentRequest,
    #[error("recent terminal text is not UTF-8")]
    InvalidRecentEncoding,
    #[error("last terminal row exceeds recent text budget")]
    RecentRowTooLarge,
}

pub type Result<T> = std::result::Result<T, VtEngineError>;

/// Terminal viewport dimensions in cells and pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TerminalGridSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_width_px: u16,
    pub cell_height_px: u16,
}

impl Default for TerminalGridSize {
    fn default() -> Self {
        Self {
            cols: 100,
            rows: 30,
            cell_width_px: 8,
            cell_height_px: 18,
        }
    }
}

bitflags! {
    /// Cell typographic attribute flags resolved from `alacritty_terminal::style::Style`.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct VtCellAttrs: u16 {
        const BOLD          = 1 << 0;
        const ITALIC        = 1 << 1;
        const FAINT         = 1 << 2;
        const BLINK         = 1 << 3;
        const INVERSE       = 1 << 4;
        const INVISIBLE     = 1 << 5;
        const STRIKETHROUGH = 1 << 6;
        const OVERLINE      = 1 << 7;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VtUnderline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

/// Contiguous run of identically styled cells within a terminal row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VtStyleRun {
    pub byte_range: Range<usize>,
    pub col_range: Range<u16>,
    pub fg: ColorRgba,
    pub bg: Option<ColorRgba>,
    /// True only when the application has not specified foreground/background colors
    /// and no inverse, faint, or invisible attribute changes their interpretation.
    pub default_colors: bool,
    pub underline_color: Option<ColorRgba>,
    pub attrs: VtCellAttrs,
    pub underline: VtUnderline,
    pub hyperlink: Option<Arc<str>>,
}

/// Per-cell byte offset and width metadata for accurate cursor / selection / link hit-testing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VtCellMetric {
    pub byte_range: Range<usize>,
    pub col: u16,
    pub width: u8,
    pub is_wide_spacer: bool,
    pub hyperlink: Option<Arc<str>>,
}

/// Immutable row snapshot reused across frames when `RowId` and dirty flags are unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VtRowSnapshot {
    pub row_id: [u64; 2],
    pub content_hash: u64,
    pub text: Arc<str>,
    pub cells: Arc<[VtCellMetric]>,
    pub runs: Arc<[VtStyleRun]>,
    pub wrapped: bool,
    pub wrap_continuation: bool,
    pub timestamp_hms: Arc<str>,
}

impl Default for VtRowSnapshot {
    fn default() -> Self {
        Self {
            row_id: [0, 0],
            content_hash: 0,
            text: Arc::from(""),
            cells: Arc::from([]),
            runs: Arc::from([]),
            wrapped: false,
            wrap_continuation: false,
            timestamp_hms: Arc::from("--:--:--"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VtCursorShape {
    #[default]
    Block,
    HollowBlock,
    Bar,
    Underline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VtCursorState {
    pub col: u16,
    pub row: u16,
    pub visible: bool,
    pub blinking: bool,
    pub password_input: bool,
    pub shape: VtCursorShape,
    pub color: ColorRgba,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VtScrollbar {
    pub total_rows: usize,
    pub offset: usize,
    pub viewport_rows: usize,
    pub viewport_active: bool,
    pub logical_line_offset: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VtModes {
    pub bracketed_paste: bool,
    pub mouse_reporting: bool,
    pub alternate_screen: bool,
    pub focus_events: bool,
    pub alt_scroll: bool,
    pub at_prompt: bool,
}

/// Semantic prompt mark reported by OSC 133/633 shell integration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptMarkKind {
    /// `A`: the shell is about to draw the prompt.
    PromptStart,
    /// `B`: the prompt has been drawn; user input follows.
    PromptEnd,
    /// `C`: the user's command is about to run.
    CommandStart,
    /// `D`: the command finished, optionally with its exit code.
    CommandEnd,
}

/// A single OSC 133/633 mark with the optional command exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PromptMark {
    pub kind: PromptMarkKind,
    pub exit_code: Option<i32>,
}

/// Metadata parsed from one input chunk.
///
/// Mark offsets are the byte offset of the mark's terminator within the chunk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetadataEvents {
    pub cwd: Option<String>,
    pub marks: Vec<(usize, PromptMark)>,
}

/// Cursor cell where a prompt mark was observed.
///
/// This is a **mark-time viewport coordinate**, not a stable scrollback
/// address: `line` is the row within the visible grid when the mark was fed
/// (0 = top row) and shifts as output scrolls, the viewport moves, or the
/// terminal reflows on resize. Consumers that need to locate the same cell
/// later must re-anchor from the current screen, not from this value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PromptPoint {
    pub line: i32,
    pub col: u16,
}

/// Shell prompt / command lifecycle derived from OSC 133/633 marks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PromptState {
    pub at_prompt: bool,
    pub exit_code: Option<i32>,
    pub prompt_start: Option<PromptPoint>,
    pub prompt_end: Option<PromptPoint>,
    pub command_start: Option<PromptPoint>,
}

/// Search match inside the visible viewport (`Ctrl+F` terminal search).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VtSearchMatch {
    pub row: u16,
    pub start_col: u16,
    pub end_col: u16,
}

/// Thread-safe, immutable terminal frame published from `TerminalEmulator` to GPUI.
#[derive(Clone, Debug)]
pub struct TerminalSnapshot {
    pub images: Arc<[media::VtImage]>,
    pub revision: u64,
    pub size: TerminalGridSize,
    pub default_fg: ColorRgba,
    pub default_bg: ColorRgba,
    pub rows: Arc<[Arc<VtRowSnapshot>]>,
    pub cursor: VtCursorState,
    pub scrollbar: VtScrollbar,
    pub modes: VtModes,
    pub title: Arc<str>,
    pub cwd: Option<Arc<str>>,
    pub search: VtSearchState,
    pub prompt: PromptState,
}

impl TerminalSnapshot {
    /// Check that an asynchronously captured viewport row still refers to the same content.
    #[must_use]
    pub fn same_viewport_row(&self, other: &Self, row: u16) -> bool {
        self.size == other.size
            && self.scrollbar.offset == other.scrollbar.offset
            && self.scrollbar.total_rows == other.scrollbar.total_rows
            && self.modes.alternate_screen == other.modes.alternate_screen
            && self
                .rows
                .get(usize::from(row))
                .zip(other.rows.get(usize::from(row)))
                .is_some_and(|(a, b)| a.row_id == b.row_id && a.content_hash == b.content_hash)
    }

    /// Returns true if viewport row `row` is a soft-wrapped overflow continuation of the previous row.
    #[must_use]
    pub fn is_row_wrap_continuation(&self, row: usize) -> bool {
        self.rows.get(row).is_some_and(|r| r.wrap_continuation)
            || (row > 0 && self.rows.get(row - 1).is_some_and(|prev| prev.wrapped))
    }

    /// Computes the last written viewport row index (`None` if the entire screen is unwritten).
    #[must_use]
    pub fn last_written_viewport_row(&self) -> Option<usize> {
        let rows = usize::from(self.size.rows).min(self.rows.len());
        if rows == 0 {
            return None;
        }
        if self.modes.alternate_screen {
            let last_non_empty = self.rows.iter().rposition(|r| !r.text.trim().is_empty());
            return if self.cursor.visible {
                Some(
                    last_non_empty
                        .unwrap_or(0)
                        .max(usize::from(self.cursor.row))
                        .min(rows - 1),
                )
            } else {
                last_non_empty.map(|r| r.min(rows - 1))
            };
        }

        let bottom_base = self
            .scrollbar
            .total_rows
            .saturating_sub(self.scrollbar.viewport_rows);
        // Any row strictly above `bottom_base` belongs to historical scrollback and is already written.
        let history_last = if self.scrollbar.offset < bottom_base {
            Some((bottom_base - 1 - self.scrollbar.offset).min(rows - 1))
        } else {
            None
        };
        let last_non_empty = self
            .rows
            .iter()
            .rposition(|r| !r.text.trim().is_empty() || r.wrap_continuation);
        let cursor_bound = self
            .cursor
            .visible
            .then_some(usize::from(self.cursor.row).min(rows - 1));

        [history_last, last_non_empty, cursor_bound]
            .into_iter()
            .flatten()
            .max()
    }

    /// Computes per-viewport-row logical line numbers for the left terminal gutter.
    /// Soft-wrapped overflow continuation rows and unwritten trailing rows return `None` (blank).
    #[must_use]
    pub fn gutter_line_numbers(&self) -> Vec<Option<usize>> {
        let rows = usize::from(self.size.rows).min(self.rows.len());
        let mut out = vec![None; rows];
        let Some(last_active) = self.last_written_viewport_row() else {
            return out;
        };

        let mut logical = if self.modes.alternate_screen {
            0
        } else {
            self.scrollbar.logical_line_offset
        };
        for (r, slot) in out.iter_mut().enumerate().take(last_active + 1) {
            if !self.is_row_wrap_continuation(r) {
                logical += 1;
                *slot = Some(logical);
            }
        }
        out
    }

    /// Logical 1-based line number of the active cursor (matching the left gutter's logical numbering).
    #[must_use]
    pub fn cursor_logical_line(&self) -> usize {
        let cur = usize::from(self.cursor.row);
        let limit = cur.min(self.rows.len().saturating_sub(1));
        let mut logical = if self.modes.alternate_screen {
            0
        } else {
            self.scrollbar.logical_line_offset
        };
        for r in 0..=limit {
            if !self.is_row_wrap_continuation(r) {
                logical += 1;
            }
        }
        logical.max(1)
    }


    /// Extracts selected text directly from the snapshot viewport rows (useful on the UI thread).
    #[must_use]
    pub fn extract_viewport_selection(&self, start: (u16, u16), end: (u16, u16)) -> String {
        let ((c0, r0), (c1, r1)) = normalize_selection(start, end);
        let mut out = String::new();
        for r in r0..=r1 {
            let Some(row) = self.rows.get(usize::from(r)) else {
                break;
            };
            let from_col = if r == r0 { c0 } else { 0 };
            let to_col = if r == r1 { c1 } else { self.size.cols };
            for cell in row.cells.iter() {
                if cell.is_wide_spacer {
                    continue;
                }
                if cell.col >= from_col && cell.col <= to_col {
                    if let Some(slice) = row.text.get(cell.byte_range.clone()) {
                        out.push_str(slice);
                    }
                }
            }
            if r < r1 && !row.wrapped {
                let trimmed = out.trim_end_matches(' ').len();
                out.truncate(trimmed);
                out.push('\n');
            }
        }
        out.trim_end_matches(' ').to_owned()
    }
    /// Searches visible rows for `query`, returning column spans for MetroTerm Find highlighting.
    #[must_use]
    pub fn find_matches(&self, query: &str, case_sensitive: bool) -> Vec<VtSearchMatch> {
        if query.is_empty() {
            return Vec::new();
        }
        let needle = if case_sensitive {
            query.to_owned()
        } else {
            query.chars().flat_map(char::to_lowercase).collect()
        };
        let mut matches = Vec::new();
        for (row_idx, row) in self.rows.iter().enumerate() {
            // Lowercasing can change both byte length and character count (e.g. İ → i + dot).
            // Keep a map back to original bytes; cell metrics describe the original row.
            let mut original_bytes = Vec::new();
            let haystack = if case_sensitive {
                row.text.to_string()
            } else {
                let mut folded = String::new();
                for (start, ch) in row.text.char_indices() {
                    let before = folded.len();
                    folded.extend(ch.to_lowercase());
                    original_bytes.extend(std::iter::repeat_n(
                        (start, start + ch.len_utf8()),
                        folded.len() - before,
                    ));
                }
                folded
            };
            let mut search_from = 0usize;
            while let Some(rel) = haystack[search_from..].find(&needle) {
                let byte_start = search_from + rel;
                let byte_end = byte_start + needle.len();
                let (original_start, original_end) = if case_sensitive {
                    (byte_start, byte_end)
                } else {
                    (original_bytes[byte_start].0, original_bytes[byte_end - 1].1)
                };
                let start_col = byte_offset_to_col(&row.cells, original_start);
                let end_col = byte_offset_to_end_col(&row.cells, original_end).max(start_col + 1);
                matches.push(VtSearchMatch {
                    row: row_idx as u16,
                    start_col,
                    end_col,
                });
                search_from = byte_start + needle.chars().next().map_or(1, char::len_utf8);
                if search_from >= haystack.len() {
                    break;
                }
            }
        }
        matches
    }

}

/// Side effects emitted while `alacritty_terminal` processes a byte stream.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VtSideEffects {
    pub pty_replies: Vec<u8>,
    pub bells: u32,
    pub title_changed: Option<String>,
    pub cwd_changed: Option<String>,
    pub clipboard_writes: Vec<String>,
    pub notifications: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VtModifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub super_key: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VtKeyAction {
    #[default]
    Press,
    Repeat,
    Release,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VtKeyInput {
    pub key: String,
    pub text: Option<String>,
    pub modifiers: VtModifiers,
    pub action: VtKeyAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VtMouseAction {
    Press,
    Release,
    Motion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VtMouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VtMouseInput {
    pub action: VtMouseAction,
    pub button: Option<VtMouseButton>,
    pub modifiers: VtModifiers,
    pub col: u16,
    pub row: u16,
    pub pixel_x: f32,
    pub pixel_y: f32,
    pub cell_width_px: u16,
    pub cell_height_px: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollCommand {
    Delta(isize),
    Top,
    Bottom,
    Row(usize),
}

fn hash_row(text: &str, runs: &[VtStyleRun], wrapped: bool, wrap_continuation: bool) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    wrapped.hash(&mut hasher);
    wrap_continuation.hash(&mut hasher);
    runs.len().hash(&mut hasher);
    for run in runs {
        run.col_range.hash(&mut hasher);
        run.byte_range.hash(&mut hasher);
        run.hyperlink.hash(&mut hasher);
        run.underline_color.hash(&mut hasher);
        run.fg.hash(&mut hasher);
        run.bg.hash(&mut hasher);
        run.default_colors.hash(&mut hasher);
        run.attrs.hash(&mut hasher);
        run.underline.hash(&mut hasher);
    }
    hasher.finish()
}

fn normalize_selection(start: (u16, u16), end: (u16, u16)) -> ((u16, u16), (u16, u16)) {
    if (start.1, start.0) <= (end.1, end.0) {
        (start, end)
    } else {
        (end, start)
    }
}

fn byte_offset_to_col(cells: &[VtCellMetric], byte_offset: usize) -> u16 {
    cells
        .iter()
        .find(|c| !c.is_wide_spacer && c.byte_range.contains(&byte_offset))
        .map_or_else(
            || cells.last().map_or(0, |c| c.col.saturating_add(1)),
            |c| c.col,
        )
}

fn byte_offset_to_end_col(cells: &[VtCellMetric], byte_end: usize) -> u16 {
    cells
        .iter()
        .rev()
        .find(|c| !c.is_wide_spacer && c.byte_range.start < byte_end)
        .map_or(0, |c| c.col.saturating_add(u16::from(c.width.max(1))))
}

/// Decodes an OSC 7 `file://hostname/path` URI or raw path into a clean display path.
#[must_use]
pub fn decode_osc7_cwd(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Ok(parsed) = url::Url::parse(trimmed) {
        if parsed.scheme() == "file" {
            if let Ok(path) = parsed.to_file_path() {
                return path.to_string_lossy().into_owned();
            }
            return parsed.path().to_owned();
        }
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_emu() -> TerminalEmulator {
        TerminalEmulator::new(
            TerminalGridSize {
                cols: 80,
                rows: 24,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            TerminalScheme::dark(),
            2_000,
        )
        .expect("init TerminalEmulator")
    }

    #[test]
    fn logical_line_capture_crosses_viewport_and_keeps_screen_isolated() {
        let mut emu = TerminalEmulator::new(
            TerminalGridSize {
                cols: 8,
                rows: 3,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            TerminalScheme::dark(),
            100,
        )
        .unwrap();
        emu.feed_bytes(b"abcdefghijklmnopqrstuvwxYZ\r\nafter\r\nlast");
        emu.scroll(ScrollCommand::Row(1));
        let snapshot = emu.snapshot(true).unwrap();
        assert_eq!(snapshot.scrollbar.offset, 1);
        assert_eq!(
            emu.viewport_logical_line(0).unwrap(),
            "abcdefghijklmnopqrstuvwxYZ"
        );
        assert_eq!(
            emu.viewport_logical_line(2).unwrap(),
            "abcdefghijklmnopqrstuvwxYZ"
        );
        assert!(emu.viewport_logical_line(3).is_err());
        emu.feed_bytes(b"\x1b[?1049h\x1b[HALT_ONLY");
        let alt = emu.snapshot(true).unwrap();
        let row = alt
            .rows
            .iter()
            .position(|r| r.text.contains("ALT_ONLY"))
            .expect("alternate screen content");
        assert_eq!(emu.viewport_logical_line(row as u16).unwrap(), "ALT_ONLY");
    }

    #[test]
    fn retained_text_includes_history_without_changing_viewport() {
        let mut emu = test_emu();
        for i in 0..80 {
            emu.feed_bytes(format!("line-{i:03}\r\n").as_bytes());
        }
        emu.scroll(ScrollCommand::Row(4));
        let before = emu.snapshot(true).unwrap().scrollbar.offset;
        let text = emu.retained_text().unwrap();
        assert!(text.contains("line-000"), "missing oldest: {text:?}");
        assert!(text.contains("line-079"), "missing latest: {text:?}");
        assert_eq!(before, emu.snapshot(true).unwrap().scrollbar.offset);
    }

    #[test]
    fn retained_ansi_preserves_color_and_normal_screen_during_alternate() {
        let mut emu = test_emu();
        for i in 0..35 {
            emu.feed_bytes(format!("line-{i:03}\r\n").as_bytes());
        }
        emu.feed_bytes(b"\x1b]2;private-title\x07\x1b]52;c;U0VDUkVU\x07\x1b[?2004hplain \x1b[1;38;2;255;170;92mRED\x1b[0m \x1b]8;;https://example.test/\x1b\\link\x1b]8;;\x1b\\ normal\r\n");
        emu.scroll(ScrollCommand::Row(3));
        let before = emu.snapshot(true).unwrap().scrollbar.offset;
        let ansi = emu.retained_ansi().unwrap();
        assert_eq!(before, emu.snapshot(true).unwrap().scrollbar.offset);
        assert!(ansi.contains("line-000"));
        assert!(!ansi.contains("private-title"));
        assert!(!ansi.contains("U0VDUkVU"));
        assert!(!ansi.contains("\x1b[?2004"));
        assert!(
            ansi.contains("\x1b]8;;https://example.test/"),
            "hyperlink should be retained"
        );
        assert!(ansi.contains("RED"));
        assert!(ansi.contains("\x1b["), "missing VT styles: {ansi:?}");
        assert!(ansi.ends_with("\x1b[0m"));
        // Replaying the styled capture must preserve the colored bold text.
        let mut replay = test_emu();
        replay.feed_bytes(ansi.as_bytes());
        let snapshot = replay.snapshot(true).unwrap();
        assert!(
            snapshot
                .rows
                .iter()
                .flat_map(|row| row.runs.iter())
                .any(|run| run.fg == ColorRgba::rgb(0xffaa5c)
                    && run.attrs.contains(VtCellAttrs::BOLD))
        );
        for mode in [47, 1047, 1049] {
            emu.feed_bytes(format!("\x1b[?{mode}hALT_ONLY").as_bytes());
            let active_before = emu.snapshot(true).unwrap();
            let alt_capture = emu.retained_ansi().unwrap();
            assert!(alt_capture.contains("RED"));
            assert!(!alt_capture.contains("ALT_ONLY"));
            let active_after = emu.snapshot(true).unwrap();
            assert!(active_after.modes.alternate_screen);
            assert_eq!(active_before.rows[0].text, active_after.rows[0].text);
            emu.feed_bytes(format!("\x1b[?{mode}l").as_bytes());
        }
        emu.feed_bytes(b"\x1b[?1049h\x1b]2;unfinished");
        assert!(emu.retained_ansi().unwrap().contains("RED"));
        let effects = emu.feed_bytes(b"-title\x07");
        assert_eq!(effects.title_changed.as_deref(), Some("unfinished-title"));
        assert!(emu.snapshot(true).unwrap().modes.alternate_screen);
        emu.feed_bytes(b"\x1b[?1049l");
        assert!(emu.retained_ansi().unwrap().contains("RED"));
    }

    #[test]
    fn image_placement_survives_ordinary_grid_resize() {
        let mut emu = test_emu();
        emu.feed_bytes(b"\x1b[3;4H\x1bP0;1q#1;2;0;100;0!16~-!16~\x1b\\");
        let before = emu.snapshot(true).unwrap();
        assert_eq!(before.images.len(), 1);
        let pixels = before.images[0].pixels.bgra.to_vec();
        emu.resize(TerminalGridSize {
            cols: 100,
            rows: 30,
            cell_width_px: 10,
            cell_height_px: 20,
        })
        .unwrap();
        let after = emu.snapshot(true).unwrap();
        assert_eq!(after.images.len(), 1);
        assert_eq!(&*after.images[0].pixels.bgra, pixels);
        assert_eq!(
            (after.images[0].viewport_col, after.images[0].viewport_row),
            (3, 2)
        );
    }

    #[test]
    fn sixel_display_mode_uses_viewport_origin_and_preserves_cursor_and_saved_cursor() {
        let mut emu = test_emu();
        emu.feed_bytes(b"\x1b[3;4H\x1b7\x1b[6;10H\x1b[?25;80h");
        let before = emu.snapshot(true).unwrap();
        assert_eq!((before.cursor.col, before.cursor.row), (9, 5));
        for b in b"\x1bP0;1q#1;2;0;100;0!16~-!16~\x1b\\" {
            emu.feed_bytes(std::slice::from_ref(b));
        }
        let snap = emu.snapshot(true).unwrap();
        assert_eq!(snap.images.len(), 1);
        assert_eq!(
            (snap.images[0].viewport_col, snap.images[0].viewport_row),
            (0, 0)
        );
        assert_eq!((snap.cursor.col, snap.cursor.row), (9, 5));
        emu.feed_bytes(b"\x1b8");
        let saved = emu.snapshot(true).unwrap();
        assert_eq!(
            (saved.cursor.col, saved.cursor.row),
            (3, 2),
            "DECSC was clobbered"
        );
        emu.feed_bytes(b"\x1b[?80l\x1b[8;12H\x1bP0;1q#1;2;100;0;0~\x1b\\");
        let scrolling = emu.snapshot(true).unwrap();
        assert!(
            scrolling
                .images
                .iter()
                .any(|im| (im.viewport_col, im.viewport_row) == (11, 7))
        );
    }

    #[cfg(any())] // Requires replacement of backend-specific fixture APIs.
    #[test]
    fn rejected_display_mode_does_not_evict_existing_images_at_budget_boundary() {
        let mut emu = test_emu();
        emu.feed_bytes(b"\x1bP0;1q#1;2;0;100;0~\x1b\\");
        assert_eq!(emu.snapshot(true).unwrap().images.len(), 1);
        emu.images_accepted = 128;
        emu.feed_bytes(b"\x1b[?80h\x1b[?6h\x1bP0;1q#1~\x1b\\");
        assert_eq!(emu.snapshot(true).unwrap().images.len(), 1);
        assert_eq!(emu.images_accepted, 128);
    }

    #[cfg(any())] // Requires replacement of backend-specific fixture APIs.
    #[test]
    fn sixel_display_mode_rejects_contexts_where_cursor_state_cannot_be_restored() {
        const IMAGE: &[u8] = b"\x1bP0;1q#1;2;0;100;0~\x1b\\";
        for setup in [b"\x1b[?6h".as_slice(), b"\x1b[?69h", b"\x1b[1;80HX"] {
            let mut emu = test_emu();
            emu.feed_bytes(b"\x1b[?80h");
            emu.feed_bytes(setup);
            let before = (
                emu.terminal.cursor_x().unwrap(),
                emu.terminal.cursor_y().unwrap(),
                emu.terminal.is_cursor_pending_wrap().unwrap(),
            );
            emu.feed_bytes(IMAGE);
            let after = (
                emu.terminal.cursor_x().unwrap(),
                emu.terminal.cursor_y().unwrap(),
                emu.terminal.is_cursor_pending_wrap().unwrap(),
            );
            assert_eq!(before, after, "cursor changed in {setup:?}");
            assert!(
                emu.snapshot(true).unwrap().images.is_empty(),
                "unsafe context {setup:?}"
            );
        }
    }

    #[test]
    fn sixel_palette_is_shared_per_session_and_resets_with_terminal_controls() {
        fn create() -> TerminalEmulator {
            TerminalEmulator::new(TerminalGridSize::default(), TerminalScheme::dark(), 100).unwrap()
        }
        fn image(emu: &mut TerminalEmulator, payload: &[u8]) -> [u8; 4] {
            emu.feed_bytes(b"\x1b[2J\x1b[H");
            for byte in payload {
                emu.feed_bytes(std::slice::from_ref(byte));
            }
            let snap = emu.snapshot(true).unwrap();
            assert_eq!(snap.images.len(), 1, "images: {:?}", snap.images);
            snap.images[0].pixels.bgra[..4].try_into().unwrap()
        }
        const USE: &[u8] = b"\x1bP0;1q#1~\x1b\\";
        const DEFINE: &[u8] = b"\x1bP0;1q#1;2;0;100;0~\x1b\\";
        let baseline = image(&mut create(), USE);
        let mut emu = create();
        assert_eq!(image(&mut emu, DEFINE), [0, 255, 0, 255]);
        assert_eq!(image(&mut emu, USE), [0, 255, 0, 255]);
        assert_eq!(
            image(&mut create(), USE),
            baseline,
            "palettes must not cross sessions"
        );
        // A failed decode cannot commit a modified palette.
        emu.feed_bytes(b"\x1bP0;1q#1;2;100;0;0!65535~\x1b\\");
        assert_eq!(image(&mut emu, USE), [0, 255, 0, 255]);
        for reset in [b"\x1bc".as_slice(), b"\x1b[!p", b"\x1b[?1;2S"] {
            assert_eq!(image(&mut emu, DEFINE), [0, 255, 0, 255]);
            for byte in reset {
                emu.feed_bytes(std::slice::from_ref(byte));
            }
            assert_eq!(image(&mut emu, USE), baseline, "reset {reset:?}");
        }
    }

    #[test]
    fn fragmented_sixel_and_iterm_output_produces_real_scrolling_placements() {
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
        let grid = TerminalGridSize {
            cols: 20,
            rows: 4,
            cell_width_px: 8,
            cell_height_px: 18,
        };
        let mut emu = TerminalEmulator::new(grid, TerminalScheme::dark(), 100).unwrap();
        let wire = format!(
            "pre\x1b]1337;File=inline=1;width=2;height=2;preserveAspectRatio=0:{PNG}\x07post"
        );
        for chunk in wire.as_bytes().chunks(3) {
            emu.feed_bytes(chunk);
        }
        let first = emu.snapshot(true).unwrap();
        assert_eq!(first.images.len(), 1);
        assert_eq!(
            (first.images[0].viewport_col, first.images[0].viewport_row),
            (3, 0)
        );
        assert_eq!(
            (first.images[0].pixels.width, first.images[0].pixels.height),
            (16, 36)
        );
        assert_eq!(&first.images[0].pixels.bgra[..4], &[0, 0, 255, 255]);
        assert!(first.rows[1].text.contains("post"));
        emu.feed_bytes(b"\r\n\x1bP0;1q#1;2;100;0;0!3@\x1b\\done");
        let second = emu.snapshot(true).unwrap();
        assert_eq!(second.images.len(), 2);
        assert!(
            second
                .images
                .iter()
                .any(|image| image.pixels.width == 3 && image.pixels.height == 6)
        );
        assert!(second.rows.iter().any(|row| row.text.contains("done")));
        emu.feed_bytes(b"\r\nline\r\nline\r\nline\r\nline");
        emu.scroll(ScrollCommand::Top);
        assert!(!emu.snapshot(true).unwrap().images.is_empty());
        emu.feed_bytes(b"\x1b[?1049h");
        assert!(emu.snapshot(true).unwrap().images.is_empty());
        emu.feed_bytes(b"\x1b[?1049l");
        emu.scroll(ScrollCommand::Top);
        assert!(!emu.snapshot(true).unwrap().images.is_empty());
    }

    #[test]
    fn kitty_png_chunking_query_placement_and_delete() {
        let mut emu = test_emu();
        let query = emu.feed_bytes(b"\x1b_Ga=q,i=31,s=1,v=1,f=24;AAAA\x1b\\");
        assert!(
            String::from_utf8_lossy(&query.pty_replies).contains("i=31;OK"),
            "{:?}",
            query.pty_replies
        );
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
        let wire = format!(
            "\x1b_Ga=t,f=100,i=42,m=1;{}\x1b\\\x1b_Gm=0;{}\x1b\\",
            &PNG[..40],
            &PNG[40..]
        );
        for chunk in wire.as_bytes().chunks(3) {
            emu.feed_bytes(chunk);
        }
        assert!(emu.snapshot(true).unwrap().images.is_empty());
        let placed = emu.feed_bytes(b"\x1b_Ga=p,i=42,p=7,z=1,C=1\x1b\\");
        assert!(
            String::from_utf8_lossy(&placed.pty_replies).contains("OK"),
            "{:?}",
            placed.pty_replies
        );
        let snap = emu.snapshot(true).unwrap();
        assert_eq!(snap.images.len(), 1);
        assert_eq!(snap.images[0].layer, media::VtImageLayer::AboveText);
        assert_eq!(&snap.images[0].pixels.bgra[..4], &[0, 0, 255, 255]);
        emu.feed_bytes(b"\x1b_Ga=d,d=I,i=42\x1b\\");
        assert!(emu.snapshot(true).unwrap().images.is_empty());
    }

    #[test]
    fn kitty_relative_placement_follows_parent_and_is_removed_with_it() {
        let mut emu = test_emu();
        emu.feed_bytes(b"\x1b_Ga=T,i=101,p=1,f=32,s=1,v=1,C=1;/wAA/w==\x1b\\");
        emu.feed_bytes(b"\x1b_Ga=t,i=102,f=32,s=1,v=1;AP8A/w==\x1b\\");
        let reply = emu.feed_bytes(b"\x1b_Ga=p,i=102,p=2,P=101,Q=1,H=2,V=1\x1b\\");
        assert!(
            String::from_utf8_lossy(&reply.pty_replies).contains("OK"),
            "{:?}",
            reply.pty_replies
        );
        let snap = emu.snapshot(true).unwrap();
        assert_eq!(snap.images.len(), 2, "{:?}", snap.images);
        assert!(
            snap.images
                .iter()
                .any(|im| (im.viewport_col, im.viewport_row) == (2, 1)),
            "{:?}",
            snap.images
        );
        emu.feed_bytes(b"\x1b_Ga=d,d=I,i=101\x1b\\");
        assert!(emu.snapshot(true).unwrap().images.is_empty());
    }

    #[test]
    fn kitty_zlib_chunking_and_reply_order() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use std::io::Write;
        let mut emu = test_emu();
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder
            .write_all(&[255, 0, 0, 255, 0, 255, 0, 255])
            .unwrap();
        let payload = STANDARD.encode(encoder.finish().unwrap());
        let cut = 4;
        let wire = format!(
            "\x1b_Ga=T,i=51,f=32,s=2,v=1,o=z,m=1,C=1;{}\x1b\\\x1b_Gm=0;{}\x1b\\",
            &payload[..cut],
            &payload[cut..]
        );
        for bytes in wire.as_bytes().chunks(2) {
            emu.feed_bytes(bytes);
        }
        let snap = emu.snapshot(true).unwrap();
        assert_eq!(snap.images.len(), 1);
        assert_eq!(
            &snap.images[0].pixels.bgra[..8],
            &[0, 0, 255, 255, 0, 255, 0, 255]
        );
        let fx = emu.feed_bytes(b"\x1b_Ga=q,i=1,f=24,s=1,v=1;AAAA\x1b\\\x1b_Ga=T,i=2,t=s;L2V0Yy9wYXNzd2Q=\x1b\\\x1b_Ga=q,i=3,f=24,s=1,v=1;AAAA\x1b\\");
        let reply = String::from_utf8(fx.pty_replies).unwrap();
        let one = reply.find("i=1;OK").unwrap();
        let two = reply.find("i=2;EACCES").unwrap();
        let three = reply.find("i=3;OK").unwrap();
        assert!(one < two && two < three, "{reply:?}");
    }

    #[test]
    fn kitty_snapshots_release_cached_pixels_and_survive_reflow() {
        let size = TerminalGridSize {
            cols: 20,
            rows: 5,
            cell_width_px: 8,
            cell_height_px: 18,
        };
        let mut emu = TerminalEmulator::new(size, TerminalScheme::dark(), 100).unwrap();
        emu.feed_bytes(
            b"abcdefghijklmnopqr\x1b_Ga=T,i=202,f=32,s=1,v=1,c=1,r=1,C=1;/wAA/w==\x1b\\",
        );
        let original = emu.snapshot(true).unwrap();
        assert_eq!(original.images.len(), 1);
        let weak = Arc::downgrade(&original.images[0].pixels);
        assert_eq!(
            (
                original.images[0].viewport_col,
                original.images[0].viewport_row
            ),
            (18, 0)
        );
        emu.resize(TerminalGridSize { cols: 10, ..size }).unwrap();
        let narrow = emu.snapshot(true).unwrap();
        assert_eq!(narrow.images.len(), 1);
        // alacritty_terminal clamps the image's column when the grid narrows.
        assert_eq!(
            (narrow.images[0].viewport_col, narrow.images[0].viewport_row),
            (9, 0)
        );
        assert_eq!(&*narrow.images[0].pixels.bgra, &[0, 0, 255, 255]);
        emu.resize(size).unwrap();
        let wide = emu.snapshot(true).unwrap();
        assert_eq!(wide.images.len(), 1);
        assert_eq!(
            (wide.images[0].viewport_col, wide.images[0].viewport_row),
            (9, 0)
        );
        emu.feed_bytes(b"\x1b_Ga=d,d=I,i=202\x1b\\");
        assert!(emu.snapshot(true).unwrap().images.is_empty());
        drop(original);
        drop(narrow);
        drop(wide);
        assert!(
            weak.upgrade().is_none(),
            "snapshot cache retained deleted pixels"
        );
    }

    #[test]
    fn kitty_repeated_placements_are_bounded() {
        let mut emu = test_emu();
        emu.feed_bytes(b"\x1b_Ga=t,i=42,f=32,s=1,v=1;/wAA/w==\x1b\\");
        for _ in 0..150 {
            emu.feed_bytes(b"\x1b_Ga=p,i=42,C=1,q=2\x1b\\");
        }
        assert_eq!(emu.snapshot(true).unwrap().images.len(), 128);
    }

    #[test]
    fn kitty_animation_frames_are_ticked_and_change_render_pixels() {
        let mut emu = test_emu();
        emu.feed_bytes(b"\x1b_Ga=T,i=11,f=24,s=1,v=1,C=1;/wAA\x1b\\");
        emu.feed_bytes(b"\x1b_Ga=f,i=11,f=24,s=1,v=1,z=20;AAD/\x1b\\");
        emu.feed_bytes(b"\x1b_Ga=a,i=11,r=1,z=20,s=3,v=1\x1b\\");
        let before = emu.snapshot(true).unwrap();
        assert_eq!(&before.images[0].pixels.bgra[..4], &[0, 0, 255, 255]);
        emu.advance_animations_at(1000);
        assert!(emu.advance_animations_at(1021));
        let after = emu.snapshot(true).unwrap();
        assert_eq!(&after.images[0].pixels.bgra[..4], &[255, 0, 0, 255]);
        assert_ne!(
            before.images[0].pixels.generation,
            after.images[0].pixels.generation
        );
    }

    #[test]
    fn chafa_kitty_transcript_renders() {
        // `chafa -f kitty` emits a chunked a=T,f=32 transmit with no explicit
        // image id (the original pseudo-tty capture lived in
        // fixtures/chafa-kitty.bin, which was never committed). Rebuild the
        // same transcript shape in code: raw RGBA payload split into chunks,
        // each chunk base64-encoded independently with its own `=` padding.
        use base64::Engine;
        let mut raw = Vec::with_capacity(64 * 64 * 4);
        for i in 0..64 * 64 {
            raw.extend_from_slice(&[(i % 256) as u8, 64, 128, 255]);
        }
        let mut data = Vec::new();
        let chunk_raw = 5400; // divisible by 3 so middle chunks need no padding
        for (i, part) in raw.chunks(chunk_raw).enumerate() {
            let more = i + 1 < raw.chunks(chunk_raw).len();
            let header = if i == 0 {
                "a=T,f=32,s=64,v=64,c=8,r=8,m=1"
            } else if more {
                "m=1"
            } else {
                "m=0"
            };
            let b64 = base64::engine::general_purpose::STANDARD.encode(part);
            data.extend_from_slice(b"\x1b_G");
            data.extend_from_slice(header.as_bytes());
            data.extend_from_slice(b";");
            data.extend_from_slice(b64.as_bytes());
            data.extend_from_slice(b"\x1b\\");
        }
        let mut emu = test_emu();
        let effects = emu.feed_bytes(&data);
        let snap = emu.snapshot(true).unwrap();
        assert!(
            !snap.images.is_empty(),
            "chafa image missing; replies={:?}",
            String::from_utf8_lossy(&effects.pty_replies)
        );
        assert!(snap.images[0].pixels.bgra.len() >= 4 * 64 * 64);
    }

    #[test]
    fn chafa_kitty_padded_chunks_with_noncanonical_bits_render() {
        // Real `chafa -f kitty` output pads every chunk as an independent
        // base64, and the final symbol may keep non-zero padding bits (`+fP=`
        // decodes to f9 f3; kitty and Python accept it). The strict STANDARD
        // decoder used to reject such chunks and drop the whole image.
        let mut data = Vec::new();
        for (header, payload) in [
            ("a=T,i=9,f=24,s=2,v=1,c=1,r=1,m=1", "AQIDBA=="),
            ("m=0", "+fP="),
        ] {
            data.extend_from_slice(b"\x1b_G");
            data.extend_from_slice(header.as_bytes());
            data.push(b';');
            data.extend_from_slice(payload.as_bytes());
            data.extend_from_slice(b"\x1b\\");
        }
        let mut emu = test_emu();
        let effects = emu.feed_bytes(&data);
        let snap = emu.snapshot(true).unwrap();
        assert!(
            !snap.images.is_empty(),
            "chafa image missing; replies={:?}",
            String::from_utf8_lossy(&effects.pty_replies)
        );
        // rgba (1,2,3,255)(4,f9,f3,255) stored channel-swapped as bgra.
        assert_eq!(
            &snap.images[0].pixels.bgra[..],
            &[3, 2, 1, 255, 0xf3, 0xf9, 4, 255]
        );
    }

    #[test]
    fn kitty_thousands_of_chunks_render() {
        use base64::Engine;
        // `chafa -f kitty` splits a photo into thousands of chunks (2842 for
        // a 1280x720 JPEG). Transfers above the old 2048-frame cap must still
        // render instead of being discarded with E2BIG.
        let mut raw = Vec::with_capacity(64 * 64 * 4);
        for i in 0..64 * 64 {
            raw.extend_from_slice(&[(i % 256) as u8, 64, 128, 255]);
        }
        let b64 = base64::engine::general_purpose::STANDARD.encode(&raw);
        let chunk_count = 3000;
        let per = b64.len().div_ceil(chunk_count);
        let mut data = Vec::new();
        let total = b64.len();
        for (i, part) in b64.as_bytes().chunks(per).enumerate() {
            let end = (i + 1) * per;
            let header = if i == 0 {
                "a=T,f=32,s=64,v=64,c=8,r=8,m=1"
            } else if end >= total {
                "m=0"
            } else {
                "m=1"
            };
            data.extend_from_slice(
                format!("\x1b_G{header};{}\x1b\\", String::from_utf8_lossy(part)).as_bytes(),
            );
        }
        assert!(chunk_count > 2048, "regression fixture must exceed old cap");
        let mut emu = test_emu();
        let effects = emu.feed_bytes(&data);
        let replies = String::from_utf8_lossy(&effects.pty_replies);
        assert!(
            !replies.contains("E2BIG"),
            "large transfer rejected: {replies}"
        );
        let snap = emu.snapshot(true).unwrap();
        assert!(
            !snap.images.is_empty(),
            "chunked image missing; replies={replies}"
        );
        assert!(snap.images[0].pixels.bgra.len() >= 4 * 64 * 64);
    }

    #[test]
    fn kitty_rejects_shared_memory_and_compression_bombs() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use std::io::Write;
        let mut emu = test_emu();
        // Shared memory (`t=s`) stays refused, as does temporary files (`t=t`).
        let reply = emu.feed_bytes(b"\x1b_Ga=T,i=3,t=s,f=100;L2V0Yy9wYXNzd2Q=\x1b\\");
        assert!(String::from_utf8_lossy(&reply.pty_replies).contains("EACCES"));
        assert!(emu.snapshot(true).unwrap().images.is_empty());
        // A file transfer (`t=f`) is allowed, but a missing path fails cleanly.
        let missing = STANDARD.encode(b"/no/such-metroterm-kitty-file.png");
        let reply = emu.feed_bytes(
            format!("\x1b_Ga=T,i=4,t=f,f=100;{missing}\x1b\\").as_bytes(),
        );
        assert!(String::from_utf8_lossy(&reply.pty_replies).contains("EBADF"));
        assert!(emu.snapshot(true).unwrap().images.is_empty());
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        encoder.write_all(&vec![0; 16 * 1024 * 1024 + 1]).unwrap();
        let payload = STANDARD.encode(encoder.finish().unwrap());
        let mut responses = Vec::new();
        for (i, chunk) in payload.as_bytes().chunks(4096).enumerate() {
            let header = if i == 0 {
                "a=T,i=7,f=32,s=1,v=1,o=z,m=1"
            } else {
                "m=1"
            };
            responses.extend(
                emu.feed_bytes(
                    format!(
                        "\x1b_G{header};{}\x1b\\",
                        std::str::from_utf8(chunk).unwrap()
                    )
                    .as_bytes(),
                )
                .pty_replies,
            );
        }
        responses.extend(emu.feed_bytes(b"\x1b_Gm=0;\x1b\\").pty_replies);
        assert!(String::from_utf8_lossy(&responses).contains("E2BIG"));
        assert!(emu.snapshot(true).unwrap().images.is_empty());
    }

    #[test]
    fn direct_kitty_input_renders_and_bad_images_do_not_swallow_following_text() {
        let mut emu =
            TerminalEmulator::new(TerminalGridSize::default(), TerminalScheme::dark(), 100)
                .unwrap();
        emu.feed_bytes(
            b"A\x1b_Ga=T,f=32,s=1,v=1,C=1;/wAA/w==\x1b\\B\x1b]1337;File=inline=1:bad!\x07C",
        );
        let snap = emu.snapshot(true).unwrap();
        assert_eq!(snap.images.len(), 1);
        assert_eq!(&snap.images[0].pixels.bgra[..4], &[0, 0, 255, 255]);
        assert!(
            snap.rows[0].text.starts_with("ABC"),
            "{:?}",
            snap.rows[0].text
        );
    }

    #[test]
    fn check_image_lifetime_when_screen_is_erased() {
        let mut emu =
            TerminalEmulator::new(TerminalGridSize::default(), TerminalScheme::dark(), 100)
                .unwrap();
        emu.feed_bytes(b"\x1bP0;1q#1;2;100;0;0!3@\x1b\\");
        assert_eq!(emu.snapshot(true).unwrap().images.len(), 1);
        emu.feed_bytes(b"\x1b[2J\x1b[H");
        assert!(
            emu.snapshot(true).unwrap().images.is_empty(),
            "erase screen should remove images"
        );
    }

    #[test]
    fn overwritten_text_remains_above_image_placement() {
        let mut emu =
            TerminalEmulator::new(TerminalGridSize::default(), TerminalScheme::dark(), 100)
                .unwrap();
        emu.feed_bytes(b"\x1bP0;1q#1;2;100;0;0!3@\x1b\\");
        assert_eq!(emu.snapshot(true).unwrap().images.len(), 1);
        emu.feed_bytes(b"\x1b[Hchanged");
        let snap = emu.snapshot(true).unwrap();
        assert_eq!(snap.images.len(), 1);
        assert_eq!(snap.images[0].layer, media::VtImageLayer::BelowText);
        assert!(snap.rows[0].text.starts_with("changed"));
    }

    #[test]
    fn direct_kitty_apc_works_after_interrupting_a_control_string() {
        for prefix in [
            b"".as_slice(),
            b"\x1b]0;title",
            b"\x1b]1337;File=inline=1:invalid",
            b"\x1bPq#1",
        ] {
            let mut emu =
                TerminalEmulator::new(TerminalGridSize::default(), TerminalScheme::dark(), 100)
                    .unwrap();
            emu.feed_bytes(prefix);
            emu.feed_bytes(b"\x1b_Ga=T,f=32,s=1,v=1;/wAA/w==\x1b\\ok");
            let snap = emu.snapshot(true).unwrap();
            assert_eq!(snap.images.len(), 1, "kitty after {prefix:?}");
            assert!(snap.rows[0].text.contains("ok"));
        }
        let mut emu =
            TerminalEmulator::new(TerminalGridSize::default(), TerminalScheme::dark(), 100)
                .unwrap();
        emu.feed_bytes(b"\x9fGa=T,f=32,s=1,v=1;/wAA/w==\x9c");
        assert!(
            emu.snapshot(true).unwrap().images.is_empty(),
            "8-bit APC bypass"
        );
        let mut emu =
            TerminalEmulator::new(TerminalGridSize::default(), TerminalScheme::dark(), 100)
                .unwrap();
        emu.feed_bytes(b"\xc2\x9fGa=T,f=32,s=1,v=1;/wAA/w==\xc2\x9c");
        assert!(
            emu.snapshot(true).unwrap().images.is_empty(),
            "UTF-8 encoded C1 bypass"
        );
    }

    #[test]
    fn excessive_sixel_is_discarded_until_terminator_and_text_resumes() {
        let mut emu =
            TerminalEmulator::new(TerminalGridSize::default(), TerminalScheme::dark(), 100)
                .unwrap();
        emu.feed_bytes(b"before\x1bPq");
        let junk = vec![b'~'; 8192];
        for _ in 0..513 {
            emu.feed_bytes(&junk);
        }
        emu.feed_bytes(b"\x1b\\after");
        let snap = emu.snapshot(true).unwrap();
        assert!(snap.images.is_empty());
        assert!(snap.rows[0].text.starts_with("beforeafter"));
    }

    #[cfg(any())] // Requires replacement of backend-specific fixture APIs.
    #[test]
    fn image_flood_has_a_hard_placement_count_budget() {
        let mut emu =
            TerminalEmulator::new(TerminalGridSize::default(), TerminalScheme::dark(), 100)
                .unwrap();
        for _ in 0..129 {
            emu.feed_bytes(b"\x1bP0;1q#1;2;100;0;0@\x1b\\");
        }
        let snap = emu.snapshot(true).unwrap();
        assert_eq!(emu.images_accepted, 1);
        assert_eq!(snap.images.len(), 1);
    }

    #[test]
    fn native_image_snapshots_track_scrollback_and_alternate_screen() {
        let grid = TerminalGridSize {
            cols: 20,
            rows: 3,
            cell_width_px: 8,
            cell_height_px: 18,
        };
        let mut emu = TerminalEmulator::new(grid, TerminalScheme::dark(), 100).unwrap();
        emu.feed_bytes(b"before\x1b_Ga=T,f=32,s=1,v=1,c=1,r=1,q=2;/wAA/w==\x1b\\after");
        let snap = emu.snapshot(true).unwrap();
        assert_eq!(snap.images.len(), 1);
        assert_eq!(
            (snap.images[0].viewport_col, snap.images[0].viewport_row),
            (6, 0)
        );
        assert_eq!(&*snap.images[0].pixels.bgra, &[0, 0, 255, 255]);
        let first_image = snap.images[0].pixels.clone();
        let reused = emu.snapshot(true).unwrap();
        assert!(Arc::ptr_eq(&first_image, &reused.images[0].pixels));
        emu.feed_bytes(b"\r\none\r\ntwo\r\nthree\r\nfour");
        assert!(emu.snapshot(true).unwrap().images.is_empty());
        emu.scroll(ScrollCommand::Top);
        assert_eq!(emu.snapshot(true).unwrap().images.len(), 1);
        emu.scroll(ScrollCommand::Bottom);
        emu.feed_bytes(b"\x1b[?1049h");
        assert!(emu.snapshot(true).unwrap().images.is_empty());
        emu.feed_bytes(b"\x1b[?1049l");
        emu.scroll(ScrollCommand::Top);
        assert_eq!(emu.snapshot(true).unwrap().images.len(), 1);
        emu.feed_bytes(b"\x1bc");
        assert!(emu.snapshot(false).unwrap().images.is_empty());
    }

    #[test]
    fn native_image_delete_refreshes_clean_snapshot() {
        let mut emu =
            TerminalEmulator::new(TerminalGridSize::default(), TerminalScheme::dark(), 100)
                .unwrap();
        emu.feed_bytes(b"\x1b_Ga=T,f=32,s=1,v=1,c=1,r=1,q=2;/wAA/w==\x1b\\");
        assert_eq!(emu.snapshot(true).unwrap().images.len(), 1);
        emu.feed_bytes(b"\x1b_Ga=d,d=A,q=2;\x1b\\");
        assert!(emu.snapshot(false).unwrap().images.is_empty());
    }

    #[test]
    fn marks_default_vs_explicit_ansi_colors_even_when_rgb_is_identical() {
        let mut emu = test_emu();
        let fg = TerminalScheme::dark().foreground;
        emu.feed_bytes(format!("plain \x1b[38;2;{};{};{}mexplicit\x1b[0m \x1b[2mfaint\x1b[0m \x1b[7minverse\x1b[0m", fg.r, fg.g, fg.b).as_bytes());
        let snap = emu.snapshot(true).unwrap();
        let row = &snap.rows[0];
        let run_at = |needle: &str| {
            let index = row.text.find(needle).unwrap();
            row.runs
                .iter()
                .find(|run| run.byte_range.contains(&index))
                .unwrap()
        };
        assert!(run_at("plain").default_colors);
        assert_eq!(run_at("explicit").fg, fg);
        assert!(!run_at("explicit").default_colors);
        assert!(!run_at("faint").default_colors);
        assert!(!run_at("inverse").default_colors);
    }

    #[test]
    fn parses_ansi_colors_osc_title_cwd_and_builds_snapshot() {
        let mut emu = test_emu();
        let fx = emu.feed_bytes(
            b"\x1b]2;MetroTerm-Alacritty\x07\x1b]7;file://localhost/home/user\x07\x1b[1;32mREADY\x1b[0m \x1b[38;2;255;170;92mOK\x1b[0m\r\n",
        );
        assert_eq!(fx.title_changed.as_deref(), Some("MetroTerm-Alacritty"));
        assert_eq!(fx.cwd_changed.as_deref(), Some("/home/user"));

        let snap = emu.snapshot(true).expect("snapshot");
        assert_eq!(snap.title.as_ref(), "MetroTerm-Alacritty");
        assert_eq!(snap.cwd.as_deref(), Some("/home/user"));
        assert!(snap.rows[0].text.starts_with("READY OK"));
        assert!(snap.rows[0].runs.len() >= 2);
        assert!(snap.rows[0].runs[0].attrs.contains(VtCellAttrs::BOLD));
        // ANSI index 2 (green) in MetroTerm Dark is #86b42b (or brightGreen #a6e22e if bold-is-bright)
        assert!(
            snap.rows[0]
                .runs
                .iter()
                .any(|r| r.fg == ColorRgba::rgb(0xffaa5c))
        );
    }

    #[test]
    fn key_encoder_and_bracketed_paste_follow_alacritty_modes() {
        let mut emu = test_emu();
        let ctrl_c = emu
            .encode_key(&VtKeyInput {
                key: "c".into(),
                text: None,
                modifiers: VtModifiers {
                    control: true,
                    ..Default::default()
                },
                action: VtKeyAction::Press,
            })
            .expect("encode ctrl+c");
        assert_eq!(ctrl_c, b"\x03");

        // Normal cursor up vs DECCKM (?1h) application cursor up
        let normal_up = emu
            .encode_key(&VtKeyInput {
                key: "up".into(),
                text: None,
                modifiers: VtModifiers::default(),
                action: VtKeyAction::Press,
            })
            .expect("up");
        assert_eq!(normal_up, b"\x1b[A");

        emu.feed_bytes(b"\x1b[?1h\x1b[?2004h");
        let app_up = emu
            .encode_key(&VtKeyInput {
                key: "up".into(),
                text: None,
                modifiers: VtModifiers::default(),
                action: VtKeyAction::Press,
            })
            .expect("app up");
        assert_eq!(app_up, b"\x1bOA");

        let pasted = emu.encode_paste("echo hi\nwhoami");
        assert_eq!(pasted, b"\x1b[200~echo hi\nwhoami\x1b[201~");
    }

    #[test]
    fn viewport_search_and_selection_extract_accurately() {
        let mut emu = test_emu();
        emu.feed_bytes(b"alpha beta gamma\r\ndelta BETA epsilon");
        let snap = emu.snapshot(true).expect("snapshot");

        let matches = snap.find_matches("beta", false);
        assert_eq!(matches.len(), 2);
        assert_eq!(
            matches[0],
            VtSearchMatch {
                row: 0,
                start_col: 6,
                end_col: 10
            }
        );
        assert_eq!(
            matches[1],
            VtSearchMatch {
                row: 1,
                start_col: 6,
                end_col: 10
            }
        );

        let formatted = emu
            .format_selection((6, 0), (10, 1), false)
            .expect("selection");
        assert_eq!(formatted, "beta gamma\ndelta BETA");
    }

    fn finish_search(emu: &mut TerminalEmulator, changed: bool) -> Arc<TerminalSnapshot> {
        emu.advance_search(changed);
        for _ in 0..1000 {
            let snap = emu.snapshot(true).unwrap();
            if !snap.search.pending {
                return snap;
            }
            emu.advance_search(false);
        }
        panic!("search failed to complete");
    }

    #[test]
    fn retained_search_finds_wrapped_wide_text_and_scrolls_to_match() {
        let mut emu = TerminalEmulator::new(
            TerminalGridSize {
                cols: 8,
                rows: 3,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            metroterm_theme::MetroTheme::for_mode(metroterm_theme::MetroThemeMode::Dark).terminal,
            100,
        )
        .unwrap();
        emu.feed_bytes("abc猫XYZ123456789xyz\r\ntarget\r\nlast\r\nmore".as_bytes());
        emu.set_search("xyz123").unwrap();
        let snap = finish_search(&mut emu, false);
        assert_eq!(snap.search.total, 1);
        assert_eq!(snap.search.selected, Some(0));
        assert_eq!(snap.scrollbar.offset, 0);
        assert_eq!(
            snap.search.active,
            vec![
                VtSearchMatch {
                    row: 0,
                    start_col: 5,
                    end_col: 8
                },
                VtSearchMatch {
                    row: 1,
                    start_col: 0,
                    end_col: 3
                },
            ]
        );
        assert_eq!(snap.search.active, snap.search.visible);
        emu.set_search("猫").unwrap();
        let snap = finish_search(&mut emu, false);
        assert_eq!(
            snap.search.active,
            vec![VtSearchMatch {
                row: 0,
                start_col: 3,
                end_col: 5
            }]
        );
        emu.set_search("").unwrap();
        assert_eq!(emu.snapshot(true).unwrap().search.total, 0);
    }

    #[test]
    fn retained_search_updates_after_output_and_history_clear() {
        let mut emu = TerminalEmulator::new(
            TerminalGridSize {
                cols: 20,
                rows: 2,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            metroterm_theme::MetroTheme::for_mode(metroterm_theme::MetroThemeMode::Dark).terminal,
            4,
        )
        .unwrap();
        emu.feed_bytes(b"alpha\r\nbeta\r\nalpha\r\nlast");
        emu.set_search("alpha").unwrap();
        let snap = finish_search(&mut emu, false);
        assert_eq!(snap.search.total, 2);
        emu.navigate_search(true).unwrap();
        assert_eq!(finish_search(&mut emu, false).search.selected, Some(1));
        emu.navigate_search(true).unwrap();
        assert_eq!(finish_search(&mut emu, false).search.selected, Some(0));
        emu.feed_bytes(b"\x1b[3J\x1b[2J\x1b[Hgone");
        let snap = finish_search(&mut emu, true);
        assert_eq!(snap.search.total, 0);
        assert!(snap.search.selected.is_none());
    }

    #[test]
    fn clear_scrollback_preserves_screen_parser_and_future_history() {
        let grid = TerminalGridSize {
            cols: 20,
            rows: 2,
            cell_width_px: 8,
            cell_height_px: 18,
        };
        let mut emu = TerminalEmulator::new(grid, TerminalScheme::dark(), 100).unwrap();
        emu.feed_bytes(b"OLDONE\r\nOLDTWO\r\nONSCREEN\r\nLAST\x1b[31");
        let before = emu.snapshot(true).unwrap();
        assert!(emu.retained_text().unwrap().contains("OLDONE"));
        emu.clear_scrollback().unwrap();
        let retained = emu.retained_text().unwrap();
        assert!(!retained.contains("OLDONE"), "{retained:?}");
        assert!(
            retained.contains("ONSCREEN") && retained.contains("LAST"),
            "{retained:?}"
        );
        let after = emu.snapshot(true).unwrap();
        assert_eq!(
            before.rows.iter().map(|r| &r.text).collect::<Vec<_>>(),
            after.rows.iter().map(|r| &r.text).collect::<Vec<_>>()
        );
        // The partial SGR must continue, not be consumed by an injected clear sequence.
        emu.feed_bytes(b"mRED\x1b[0m\r\nNEWLINE\r\nANOTHER");
        let retained = emu.retained_text().unwrap();
        assert!(
            retained.contains("RED") && retained.contains("NEWLINE"),
            "{retained:?}"
        );
        let snapshot = emu.snapshot(true).unwrap();
        assert!(snapshot.scrollbar.total_rows > usize::from(grid.rows));
    }

    #[test]
    fn clear_scrollback_refreshes_search_and_scrolled_view() {
        let grid = TerminalGridSize {
            cols: 20,
            rows: 2,
            cell_width_px: 8,
            cell_height_px: 18,
        };
        let mut emu = TerminalEmulator::new(grid, TerminalScheme::dark(), 100).unwrap();
        emu.feed_bytes(b"OLDMATCH\r\nOTHER\r\nLAST\r\nTAIL");
        emu.set_search("OLDMATCH").unwrap();
        assert_eq!(finish_search(&mut emu, false).search.total, 1);
        emu.scroll(ScrollCommand::Top);
        emu.clear_scrollback().unwrap();
        let after = finish_search(&mut emu, true);
        assert_eq!(after.search.total, 0, "{:?}", after.search);
        assert!(after.search.selected.is_none());
        assert_eq!(after.scrollbar.total_rows, after.scrollbar.viewport_rows);
        assert!(after.rows.iter().any(|r| r.text.contains("TAIL")));
    }

    #[test]
    fn clear_scrollback_while_alternate_screen_preserves_both_visible_screens() {
        let grid = TerminalGridSize {
            cols: 20,
            rows: 2,
            cell_width_px: 8,
            cell_height_px: 18,
        };
        let mut emu = TerminalEmulator::new(grid, TerminalScheme::dark(), 100).unwrap();
        emu.feed_bytes(b"OLD\r\nPRIMARY\r\nLAST\x1b[?1049hALT");
        emu.clear_scrollback().unwrap();
        let alternate = emu.snapshot(true).unwrap();
        assert!(alternate.modes.alternate_screen);
        assert!(alternate.rows.iter().any(|r| r.text.contains("ALT")));
        emu.feed_bytes(b"\x1b[?1049l");
        let normal = emu.retained_text().unwrap();
        assert!(!normal.contains("OLD"));
        assert!(normal.contains("PRIMARY") && normal.contains("LAST"));
    }

    #[cfg(any())] // Requires replacement of backend-specific fixture APIs.
    #[test]
    fn scrollback_limit_uses_lines_and_a_separate_byte_budget() {
        let emu = test_emu();
        assert_eq!(emu.terminal.scrollback_max_lines().unwrap(), Some(2000));
        assert_eq!(
            emu.terminal.scrollback_max_bytes().unwrap(),
            Some(64 * 1024 * 1024)
        );
    }

    #[test]
    fn retained_search_drops_evicted_rows() {
        let mut emu = TerminalEmulator::new(
            TerminalGridSize {
                cols: 20,
                rows: 3,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            metroterm_theme::TerminalScheme::dark(),
            0,
        )
        .unwrap();
        emu.feed_bytes(b"ancientneedle\r\n");
        emu.set_search("ancientneedle").unwrap();
        assert_eq!(finish_search(&mut emu, false).search.total, 1);
        for _ in 0..4000 {
            emu.feed_bytes(b"xxxxxxxxxxxxxxxxxxx\r\n");
        }
        let snap = finish_search(&mut emu, true);
        assert!(
            !emu.retained_text().unwrap().contains("ancientneedle"),
            "fixture did not evict the row: {:?}",
            snap.scrollbar
        );
        assert_eq!(snap.search.total, 0);
        assert!(snap.search.selected.is_none());
    }

    #[test]
    fn retained_search_drops_pruned_history_under_sustained_output() {
        let mut emu = TerminalEmulator::new(
            TerminalGridSize {
                cols: 20,
                rows: 3,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            metroterm_theme::TerminalScheme::dark(),
            4000,
        )
        .unwrap();
        emu.feed_bytes(b"prunedneedle\r\n");
        emu.set_search("prunedneedle").unwrap();
        assert_eq!(finish_search(&mut emu, false).search.total, 1);
        for _ in 0..12000 {
            emu.feed_bytes(b"xxxxxxxxxxxxxxxxxxx\r\n");
        }
        let snap = finish_search(&mut emu, true);
        assert!(
            !emu.retained_text().unwrap().contains("prunedneedle"),
            "fixture did not evict the row: {:?}",
            snap.scrollbar
        );
        assert_eq!(snap.search.total, 0);
        assert!(snap.search.selected.is_none());
    }

    #[test]
    fn selection_marks_exact_join_wraps_and_wide_cells() {
        let mut emu = TerminalEmulator::new(
            TerminalGridSize {
                cols: 8,
                rows: 4,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            metroterm_theme::TerminalScheme::dark(),
            1000,
        )
        .unwrap();
        emu.feed_bytes("12345猫abc\r\n猫ab猫ab".as_bytes());
        let snap = emu.snapshot(true).unwrap();
        let hits = snap.selection_matches("猫ab");
        assert_eq!(
            hits,
            vec![
                VtSearchMatch {
                    row: 0,
                    start_col: 5,
                    end_col: 8
                },
                VtSearchMatch {
                    row: 1,
                    start_col: 0,
                    end_col: 1
                },
                VtSearchMatch {
                    row: 2,
                    start_col: 0,
                    end_col: 4
                },
                VtSearchMatch {
                    row: 2,
                    start_col: 4,
                    end_col: 8
                },
            ]
        );
        assert_eq!(
            snap.other_selection_matches("猫ab", (5, 0), (0, 1)),
            vec![
                VtSearchMatch {
                    row: 2,
                    start_col: 0,
                    end_col: 4
                },
                VtSearchMatch {
                    row: 2,
                    start_col: 4,
                    end_col: 8
                },
            ]
        );
        assert!(snap.selection_matches("猫AB").is_empty());
        assert!(snap.selection_matches("   ").is_empty());
        assert!(snap.selection_matches("x\ny").is_empty());
        assert!(snap.selection_matches(&"x".repeat(257)).is_empty());
    }

    #[test]
    fn retained_search_follows_live_output_and_alternate_screen() {
        let mut emu = test_emu();
        emu.feed_bytes(b"one needle");
        emu.set_search("needle").unwrap();
        assert_eq!(finish_search(&mut emu, false).search.total, 1);
        emu.feed_bytes(b"\r\nanother NEEDLE");
        assert_eq!(finish_search(&mut emu, true).search.total, 2);
        emu.feed_bytes(b"\x1b[?1049halt needle");
        assert_eq!(finish_search(&mut emu, true).search.total, 1);
        emu.feed_bytes(b"\x1b[?1049l");
        assert_eq!(finish_search(&mut emu, true).search.total, 2);
    }

    #[test]
    fn viewport_search_maps_case_expansion_and_wide_cells_to_original_columns() {
        let mut emu = test_emu();
        emu.feed_bytes("İ猫BETA".as_bytes());
        let snap = emu.snapshot(true).expect("snapshot");
        let beta = snap.find_matches("beta", false);
        assert_eq!(beta.len(), 1);
        assert_eq!((beta[0].start_col, beta[0].end_col), (3, 7));
        let wide = snap.find_matches("猫b", false);
        assert_eq!((wide[0].start_col, wide[0].end_col), (1, 4));
        let expanded = snap.find_matches("i\u{307}", false);
        assert_eq!((expanded[0].start_col, expanded[0].end_col), (0, 1));
        assert!(snap.find_matches("beta", true).is_empty());
        emu.feed_bytes(" ΟΣ".as_bytes());
        let snap = emu.snapshot(true).expect("snapshot");
        assert_eq!(snap.find_matches("ΟΣ", false).len(), 1);
    }

    #[test]
    fn encodes_sgr_mouse_clicks_and_wheel_for_tui_commands() {
        let mut emu = test_emu();
        // Enable Normal mouse tracking (?1000h) + SGR extended coordinates (?1006h) as used by htop/btop/top/vim
        emu.feed_bytes(b"\x1b[?1000h\x1b[?1006h");

        let press = emu
            .encode_mouse(&VtMouseInput {
                action: VtMouseAction::Press,
                button: Some(VtMouseButton::Left),
                modifiers: VtModifiers::default(),
                col: 11,
                row: 4,
                pixel_x: 0.0,
                pixel_y: 0.0,
                cell_width_px: 8,
                cell_height_px: 18,
            })
            .expect("mouse press");
        assert_eq!(press, b"\x1b[<0;12;5M");

        let release = emu
            .encode_mouse(&VtMouseInput {
                action: VtMouseAction::Release,
                button: Some(VtMouseButton::Left),
                modifiers: VtModifiers::default(),
                col: 11,
                row: 4,
                pixel_x: 0.0,
                pixel_y: 0.0,
                cell_width_px: 8,
                cell_height_px: 18,
            })
            .expect("mouse release");
        assert_eq!(release, b"\x1b[<0;12;5m");

        let wheel = emu
            .encode_mouse(&VtMouseInput {
                action: VtMouseAction::Press,
                button: Some(VtMouseButton::WheelUp),
                modifiers: VtModifiers::default(),
                col: 11,
                row: 4,
                pixel_x: 0.0,
                pixel_y: 0.0,
                cell_width_px: 8,
                cell_height_px: 18,
            })
            .expect("mouse wheel");
        assert_eq!(wheel, b"\x1b[<64;12;5M");
    }

    #[test]
    fn cursor_stays_visible_after_scrollback_overflow_and_tracks_scroll() {
        let mut emu = test_emu();
        for i in 1..=60 {
            emu.feed_bytes(format!("line {i}\r\n").as_bytes());
        }
        emu.feed_bytes(b"prompt$ ");
        let snap = emu.snapshot(true).expect("snapshot after 60 lines");
        assert!(
            snap.scrollbar.offset > 0,
            "scrollback offset advances from top"
        );
        assert!(snap.scrollbar.viewport_active);
        assert!(
            snap.cursor.visible,
            "cursor must stay visible when pinned at bottom of scrollback"
        );

        emu.scroll(ScrollCommand::Delta(-15));
        let scrolled = emu.snapshot(true).expect("scrolled up snapshot");
        assert!(!scrolled.scrollbar.viewport_active);
        assert!(!scrolled.cursor.visible);

        emu.scroll(ScrollCommand::Bottom);
        let bottom = emu.snapshot(true).expect("returned to bottom snapshot");
        assert!(bottom.scrollbar.viewport_active);
        assert!(bottom.cursor.visible);
    }

    #[test]
    fn alternate_screen_wrapped_rows_do_not_gain_line_numbers() {
        let mut emu = TerminalEmulator::new(
            TerminalGridSize {
                cols: 5,
                rows: 5,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            TerminalScheme::dark(),
            100,
        )
        .unwrap();
        emu.feed_bytes(b"\x1b[?1049habcdefgh\r\nnext");
        let snap = emu.snapshot(true).unwrap();
        assert!(snap.modes.alternate_screen);
        assert_eq!(
            snap.gutter_line_numbers(),
            vec![Some(1), None, Some(2), None, None]
        );
        assert_eq!(snap.cursor_logical_line(), 2);
        assert_ne!(&*snap.rows[0].timestamp_hms, "--:--:--");
        assert_ne!(&*snap.rows[1].timestamp_hms, "--:--:--");
        assert_ne!(&*snap.rows[2].timestamp_hms, "--:--:--");
    }

    #[test]
    fn blank_newlines_have_observed_timestamps_but_unwritten_rows_do_not() {
        let mut emu = TerminalEmulator::new(
            TerminalGridSize {
                cols: 10,
                rows: 6,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            TerminalScheme::dark(),
            100,
        )
        .unwrap();
        emu.feed_bytes(b"first\r\n\r\n");
        let snap = emu.snapshot(true).unwrap();
        for row in &snap.rows[..3] {
            assert_ne!(&*row.timestamp_hms, "--:--:--");
        }
        assert_eq!(&*snap.rows[3].timestamp_hms, "--:--:--");
        assert_eq!(
            snap.gutter_line_numbers(),
            vec![Some(1), Some(2), Some(3), None, None, None]
        );
    }

    #[test]
    fn soft_wrapped_overflow_rows_leave_gutter_line_numbers_blank_and_preserve_logical_sequence() {
        let mut emu = TerminalEmulator::new(
            TerminalGridSize {
                cols: 10,
                rows: 6,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            TerminalScheme::dark(),
            200,
        )
        .expect("init narrow emulator");

        // Logical line 1: 25 chars -> wraps across 3 visual rows (0, 1, 2)
        // Logical line 2: "short" -> 1 visual row (3)
        // Logical line 3: prompt on row 4
        emu.feed_bytes(b"1234567890abcdefghij12345\r\nshort\r\n> ");
        let snap = emu.snapshot(true).expect("wrapped snapshot");
        assert!(!snap.rows[0].wrap_continuation && snap.rows[0].wrapped);
        assert!(snap.rows[1].wrap_continuation && snap.rows[1].wrapped);
        assert!(snap.rows[2].wrap_continuation && !snap.rows[2].wrapped);
        assert!(!snap.rows[3].wrap_continuation && !snap.rows[3].wrapped);

        let nums = snap.gutter_line_numbers();
        assert_eq!(nums, vec![Some(1), None, None, Some(2), Some(3), None]);
        assert_eq!(snap.cursor_logical_line(), 3);

        // Push more lines so wrapped line 1 partially scrolls into scrollback (`offset == 1`,
        // meaning viewport row 0 is now the continuation row "abcdefghij"!)
        emu.feed_bytes(b"line3\r\nline4\r\n");
        let scrolled_snap = emu.snapshot(true).expect("scrolled snapshot");
        assert!(scrolled_snap.scrollbar.offset >= 1);
        // Scroll directly to `Row(1)` so viewport row 0 is the 2nd visual row of logical line 1
        emu.scroll(ScrollCommand::Row(1));
        let mid_wrap = emu.snapshot(true).expect("mid-wrap viewport");
        assert!(mid_wrap.rows[0].wrap_continuation);
        let mid_nums = mid_wrap.gutter_line_numbers();
        assert_eq!(mid_nums[0], None, "continuation row at top stays blank");
        assert_eq!(mid_nums[1], None, "second continuation row stays blank");
        assert_eq!(
            mid_nums[2],
            Some(2),
            "next logical line continues at 2 without skipping"
        );
    }

    #[test]
    fn prompt_marks_survive_chunk_splits() {
        let mut emu =
            TerminalEmulator::new(TerminalGridSize::default(), TerminalScheme::dark(), 10).unwrap();
        for chunk in [
            b"\x1b]133;A\x07$ ".as_slice(),
            b"\x1b]133;B\x07ls\r\n",
            b"\x1b]133;C;ls\x07out\r\n\x1b]133;D;0\x07",
        ] {
            emu.feed_bytes(chunk);
        }
        let snap = emu.snapshot(true).unwrap();
        assert!(snap.prompt.at_prompt);
        assert_eq!(snap.prompt.exit_code, Some(0));
        assert!(snap.prompt.prompt_start.is_some());
        assert!(snap.prompt.command_start.is_some());
    }

    #[test]
    fn kitty_file_transfer_and_unicode_placeholders_render() {
        use base64::{Engine, engine::general_purpose::STANDARD};

        // A 2x2 raw RGBA image written to a real file, then referenced with the
        // `t=f` (file) medium that cc-dsh-like uses.
        let pixels = [
            255u8, 0, 0, 255, // (0,0) red
            0, 255, 0, 255, // (1,0) green
            0, 0, 255, 255, // (0,1) blue
            255, 255, 0, 255, // (1,1) yellow
        ];
        let path = std::env::temp_dir().join(format!(
            "metroterm-kitty-ft-{}-{:?}.bin",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::write(&path, pixels).expect("write fixture image");
        let encoded = STANDARD.encode(path.to_string_lossy().as_bytes());

        let mut emu = test_emu();
        let transmit =
            format!("\x1b_Ga=T,U=1,q=2,f=32,t=f,i=42,s=2,v=2,c=2,r=2;{encoded}\x1b\\");
        emu.feed_bytes(transmit.as_bytes());
        assert!(
            emu.snapshot(true).unwrap().images.is_empty(),
            "a virtual placement must not draw until placeholders appear"
        );

        // Two rows of two U+10EEEE cells; foreground truecolor #00002a encodes
        // image id 42 in its low 24 bits; combining diacritics give row/column.
        let diacritic = |index: usize| ['\u{0305}', '\u{030d}', '\u{030e}'][index];
        let mut cells = String::from("\x1b[38;2;0;0;42m");
        for row in 0..2 {
            for col in 0..2 {
                cells.push_str(&format!(
                    "\x1b[{};{}H\u{10EEEE}{}{}",
                    row + 1,
                    col + 1,
                    diacritic(row),
                    diacritic(col)
                ));
            }
        }
        emu.feed_bytes(cells.as_bytes());
        let snapshot = emu.snapshot(true).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(
            snapshot.images.len(),
            4,
            "each placeholder cell paints one image crop"
        );
        for image in snapshot.images.iter() {
            assert_eq!(
                image.pixel_width, 8,
                "a crop spans exactly one cell's width"
            );
            assert!(image.pixel_height >= 1 && image.source_width >= 1 && image.source_height >= 1);
        }
        let top_left = snapshot
            .images
            .iter()
            .find(|i| i.viewport_col == 0 && i.viewport_row == 0)
            .expect("top-left crop");
        assert_eq!((top_left.source_x, top_left.source_y), (0, 0));
        let bottom_right = snapshot
            .images
            .iter()
            .find(|i| i.viewport_col == 1 && i.viewport_row == 1)
            .expect("bottom-right crop");
        assert!(
            bottom_right.source_x >= 1 && bottom_right.source_y >= 1,
            "bottom-right cell samples the bottom-right slice"
        );

        // The placeholder text must not leak as a tofu glyph: it renders blank.
        assert!(!snapshot.rows[0].text.contains('\u{10EEEE}'));
    }

    #[test]
    fn kitty_file_png_unicode_placeholders_match_engine_transcript() {
        use base64::{Engine, engine::general_purpose::STANDARD};

        // Mirror the command Claude Code's cc-dsh-like portrait emits:
        // a=T,U=1,q=1,f=100,t=f,i=<id>,c=<cols>,r=<rows> with a base64 file path.
        let image = image::RgbaImage::from_pixel(4, 2, image::Rgba([10, 20, 30, 255]));
        let path = std::env::temp_dir().join(format!(
            "metroterm-kitty-png-{}-{:?}.png",
            std::process::id(),
            std::thread::current().id()
        ));
        image::DynamicImage::ImageRgba8(image)
            .save(&path)
            .expect("save png fixture");
        let encoded = STANDARD.encode(path.to_string_lossy().as_bytes());
        let id: u32 = 16_248_172; // 0xf7ed6c -> truecolor (247, 237, 108)
        let mut emu = test_emu();
        let transmit = format!(
            "\x1b_Ga=T,U=1,q=1,f=100,t=f,i={id},c=2,r=1;{encoded}\x1b\\"
        );
        emu.feed_bytes(transmit.as_bytes());

        // Two placeholder cells with foreground (247,237,108) = id low 24 bits.
        let mut cells = String::from("\x1b[38;2;247;237;108m\x1b[1;1H");
        cells.push_str("\u{10EEEE}\u{0305}\u{0305}"); // row 0, col 0
        cells.push_str("\u{10EEEE}\u{0305}\u{030d}"); // row 0, col 1
        emu.feed_bytes(cells.as_bytes());
        let snapshot = emu.snapshot(true).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(snapshot.images.len(), 2, "two placeholder cells -> two crops");
        for crop in snapshot.images.iter() {
            assert_eq!(crop.pixels.width, 4);
            assert_eq!(crop.pixels.height, 2);
            assert_eq!(crop.source_height, 2);
            assert_eq!(crop.source_width, 2);
        }
        let left = snapshot
            .images
            .iter()
            .find(|i| i.viewport_col == 0)
            .expect("left crop");
        let right = snapshot
            .images
            .iter()
            .find(|i| i.viewport_col == 1)
            .expect("right crop");
        assert_eq!(left.source_x, 0);
        assert_eq!(right.source_x, 2);
    }
}
