//! Pure helpers for the inline ghost suggestion: read the input line, derive a
//! history suffix, and decide whether a key accepts it.
//!
//! Everything here works on a published [`TerminalSnapshot`]; no GPUI or
//! terminal lock is touched, so the functions stay cheap and unit-testable.
//! The render path and the terminal key handler consume these helpers.

use unicode_width::UnicodeWidthChar;

use crate::history::History;
use crate::render::GhostGlyphs;
use metroterm_vt::{PromptState, TerminalSnapshot, VtCursorState, VtRowSnapshot};

/// The user's current input line inside the shell prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputLine {
    /// Viewport row holding the cursor.
    pub row: usize,
    /// Cursor column within `row`.
    pub cursor_col: usize,
    /// Number of blank columns immediately right of the cursor.
    pub blank_run: usize,
    /// Text between the prompt end and the cursor.
    pub text: String,
}

/// Build a column-indexed character map for one row.
///
/// Wide characters occupy their leading column; their spacer column stays
/// `None`, matching how the renderer lays cells out.
fn row_char_map(row: &VtRowSnapshot, cols: usize) -> Vec<Option<char>> {
    let mut map = vec![None; cols];
    for cell in row.cells.iter().filter(|cell| !cell.is_wide_spacer) {
        let Some(ch) = row
            .text
            .get(cell.byte_range.clone())
            .and_then(|text| text.chars().next())
        else {
            continue;
        };
        if let Some(slot) = map.get_mut(usize::from(cell.col)) {
            *slot = Some(ch);
        }
    }
    map
}

/// Whether a column is blank: unwritten (`None`) or a literal space.
fn is_blank(map: &[Option<char>], col: usize) -> bool {
    match map.get(col) {
        None | Some(None) | Some(Some(' ')) => true,
        Some(Some(_)) => false,
    }
}

/// Read the current shell input line from a snapshot.
///
/// Returns `None` unless the shell reports `at_prompt`, the main screen is
/// showing, the viewport is not scrolled back, the prompt end and cursor share
/// one unwrapped row, and the cursor sits right of the prompt end.
pub fn read_input_line(
    snap: &TerminalSnapshot,
    prompt: &PromptState,
    cursor: &VtCursorState,
) -> Option<InputLine> {
    if !prompt.at_prompt || snap.modes.alternate_screen || !snap.scrollbar.viewport_active {
        return None;
    }
    let prompt_end = prompt.prompt_end?;
    if prompt_end.line < 0 || prompt_end.line != i32::from(cursor.row) {
        return None;
    }
    let row_index = usize::from(cursor.row);
    if row_index >= usize::from(snap.size.rows) {
        return None;
    }
    let row = snap.rows.get(row_index)?;
    if row.wrapped || row.wrap_continuation {
        return None;
    }
    let cols = usize::from(snap.size.cols);
    let start_col = usize::from(prompt_end.col);
    let cursor_col = usize::from(cursor.col);
    if cursor_col <= start_col {
        return None;
    }
    let map = row_char_map(row, cols);
    let mut text = String::new();
    let mut col = start_col;
    while col < cursor_col {
        match map.get(col).copied().flatten() {
            Some(ch) => {
                text.push(ch);
                col += ch.width().unwrap_or(1).max(1);
            }
            None => {
                text.push(' ');
                col += 1;
            }
        }
    }
    if text.trim().is_empty() {
        return None;
    }
    let mut blank_run = 0;
    let mut col = cursor_col;
    while col < cols && is_blank(&map, col) {
        blank_run += 1;
        col += 1;
    }
    if blank_run == 0 {
        return None;
    }
    Some(InputLine {
        row: row_index,
        cursor_col,
        blank_run,
        text,
    })
}

/// Find the most recent history suffix that extends `line`.
///
/// Entries are scanned newest-first. A candidate must be longer than `line`,
/// start with it, and not have failed (`exit != Some(≠0)`). A match recorded in
/// the current `cwd` wins; with no `cwd`, the newest match wins. Otherwise the
/// newest match from another directory is returned.
pub fn ghost_suffix(line: &str, history: &History, cwd: Option<&str>) -> Option<String> {
    if line.is_empty() {
        return None;
    }
    let mut elsewhere: Option<&str> = None;
    for entry in history.entries.iter().rev() {
        if entry.len() <= line.len() || !entry.starts_with(line) {
            continue;
        }
        if history
            .meta
            .get(entry)
            .is_some_and(|meta| meta.exit.is_some_and(|code| code != 0))
        {
            continue;
        }
        let here = cwd.is_some_and(|cwd| {
            history
                .cwds
                .get(entry)
                .is_some_and(|cwds| cwds.contains(cwd))
        });
        if cwd.is_none() || here {
            return Some(entry[line.len()..].to_string());
        }
        if elsewhere.is_none() {
            elsewhere = Some(entry);
        }
    }
    elsewhere.map(|entry| entry[line.len()..].to_string())
}

/// Display width of `s` in terminal columns.
pub fn str_columns(s: &str) -> usize {
    s.chars().map(|ch| ch.width().unwrap_or(0)).sum()
}

/// Compute the ghost suffix to draw for the current snapshot.
///
/// Returns `None` when disabled, when there is no readable input line, or when
/// the suffix would not fit in the blank columns right of the cursor.
pub fn compute_ghost(
    snap: &TerminalSnapshot,
    history: &History,
    enabled: bool,
) -> Option<GhostGlyphs> {
    if !enabled {
        return None;
    }
    let line = read_input_line(snap, &snap.prompt, &snap.cursor)?;
    if line.text.is_empty() {
        return None;
    }
    let suffix = ghost_suffix(&line.text, history, snap.cwd.as_deref())?;
    let width = str_columns(&suffix);
    if width > line.blank_run || line.cursor_col + width > usize::from(snap.size.cols) {
        return None;
    }
    Some(GhostGlyphs {
        row: line.row,
        col: line.cursor_col,
        text: suffix,
    })
}

/// Bytes to send when `key` accepts the visible ghost, if it should.
///
/// Only an unmodified `→` and `Ctrl-E` accept. `Ctrl-F` is deliberately not an
/// accept key: it stays bound to Find. A selection, an open Find bar, or a
/// session that is not at the prompt suppresses acceptance.
#[allow(clippy::too_many_arguments)] // mirrors the key-event modifiers
pub fn accept_bytes(
    ghost: Option<&GhostGlyphs>,
    key: &str,
    ctrl: bool,
    shift: bool,
    alt: bool,
    platform: bool,
    has_selection: bool,
    find_open: bool,
    at_prompt: bool,
) -> Option<Vec<u8>> {
    if find_open || has_selection || !at_prompt {
        return None;
    }
    let ghost = ghost?;
    let unmodified = !ctrl && !shift && !alt && !platform;
    let accepts = (unmodified && key.eq_ignore_ascii_case("right"))
        || (ctrl && !shift && !alt && !platform && key.eq_ignore_ascii_case("e"));
    accepts.then(|| ghost.text.as_bytes().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::render::GhostGlyphs;
    use metroterm_theme::TerminalScheme;
    use metroterm_vt::{TerminalEmulator, TerminalGridSize, TerminalSnapshot};
    use std::sync::Arc;

    fn snap_with(seq: &[u8]) -> Arc<TerminalSnapshot> {
        let grid = TerminalGridSize {
            cols: 20,
            rows: 4,
            cell_width_px: 8,
            cell_height_px: 18,
        };
        let mut emu = TerminalEmulator::new(grid, TerminalScheme::dark(), 64).unwrap();
        emu.feed_bytes(seq);
        emu.snapshot(true).unwrap()
    }

    // OSC 133;A(prompt start) + 提示符文本 + 133;B(prompt end) + 输入 "ls"
    const PROMPT_LS: &[u8] = b"\x1b]133;A\x07$ \x1b]133;B\x07ls";

    #[test]
    fn reads_the_typed_input_line() {
        let snap = snap_with(PROMPT_LS);
        let line = read_input_line(&snap, &snap.prompt, &snap.cursor).expect("line");
        assert_eq!(line.text, "ls");
        assert_eq!(line.row, usize::from(snap.cursor.row));
        assert!(line.blank_run >= 1);
    }

    #[test]
    fn no_ghost_when_program_running() {
        // 追加 133;C（命令开始）→ at_prompt=false
        let snap = snap_with(b"\x1b]133;A\x07$ \x1b]133;B\x07ls\x1b]133;C\x07");
        assert!(read_input_line(&snap, &snap.prompt, &snap.cursor).is_none());
    }

    #[test]
    fn ghost_prefers_recent_prefix_and_skips_failed_and_prefers_cwd() {
        let mut h = History::default();
        h.record("ls -la", Some("/a"), Some(1), Some(0));
        h.record("ls /bin -alh", Some("/b"), Some(2), Some(0));
        h.record("ls nope", Some("/a"), Some(3), Some(1)); // 退出码非 0，不作候选
        assert_eq!(ghost_suffix("ls", &h, Some("/a")).as_deref(), Some(" -la")); // 同目录优先于更近的 /b
        assert_eq!(ghost_suffix("ls", &h, None).as_deref(), Some(" /bin -alh")); // 无 cwd：取最近合法
        assert_eq!(ghost_suffix("ls -la", &h, Some("/a")), None); // 已完整/无更长
        assert_eq!(ghost_suffix("", &h, Some("/a")), None);
    }

    #[test]
    fn compute_ghost_end_to_end_respects_blank_run_and_cjk_width() {
        let mut h = History::default();
        h.record("ls 你好", None, Some(1), Some(0));
        let snap = snap_with(PROMPT_LS);
        let g = compute_ghost(&snap, &h, true).expect("ghost");
        assert_eq!(g.text, " 你好");
        assert_eq!(g.col, usize::from(snap.cursor.col));
        assert_eq!(str_columns(" 你好"), 5, "空格1 + 两个宽字符各2");
        assert!(compute_ghost(&snap, &h, false).is_none(), "关闭时无 ghost");
    }

    #[test]
    fn accept_only_right_and_ctrl_e() {
        let g = GhostGlyphs {
            row: 0,
            col: 3,
            text: " -la".into(),
        };
        let none = |k: &str, c: bool| {
            accept_bytes(Some(&g), k, c, false, false, false, false, false, true)
        };
        assert_eq!(none("right", false), Some(b" -la".to_vec()));
        assert_eq!(none("e", true), Some(b" -la".to_vec()));
        assert_eq!(none("f", true), None, "ctrl-f 不接受");
        assert_eq!(
            accept_bytes(
                Some(&g),
                "right",
                false,
                true,
                false,
                false,
                false,
                false,
                true
            ),
            None,
            "带 shift 不接受"
        );
        assert_eq!(
            accept_bytes(
                Some(&g),
                "right",
                false,
                false,
                false,
                false,
                true,
                false,
                true
            ),
            None,
            "有选区不接受"
        );
        assert_eq!(
            accept_bytes(
                Some(&g),
                "right",
                false,
                false,
                false,
                false,
                false,
                true,
                true
            ),
            None,
            "find 打开不接受"
        );
        assert_eq!(
            accept_bytes(
                Some(&g),
                "right",
                false,
                false,
                false,
                false,
                false,
                false,
                false
            ),
            None,
            "非 prompt 不接受"
        );
    }
}
