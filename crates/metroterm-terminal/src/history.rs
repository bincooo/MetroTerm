//! Local shell-history store used to seed ghost suggestions.
//!
//! Loads `$HISTFILE` / the default file for the active shell, parses the three
//! common on-disk formats (bash, zsh — including `metafy` decoding, fish), and
//! records commands captured live in this session. The prompt and ghost
//! suggestion paths consume `load_local` / `record` / `from_raw`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Cap on retained live entries, so a long-lived session cannot grow unbounded.
const MAX_ENTRIES: usize = 5000;

/// Per-command metadata captured alongside the command text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EntryMeta {
    pub ts: Option<u64>,
    pub exit: Option<i32>,
}

/// An in-memory history of commands plus their metadata and recorded cwds.
#[derive(Default)]
pub struct History {
    pub entries: Vec<String>,
    pub meta: HashMap<String, EntryMeta>,
    pub cwds: HashMap<String, HashSet<String>>,
}

/// A single parsed record before it is folded into a [`History`].
pub(crate) struct Raw {
    pub cmd: String,
    pub cwd: Option<String>,
    pub ts: Option<u64>,
    pub exit: Option<i32>,
}

impl Raw {
    fn bare(cmd: impl Into<String>) -> Self {
        Self {
            cmd: cmd.into(),
            cwd: None,
            ts: None,
            exit: None,
        }
    }
}

impl History {
    /// Load history seeded from a local shell's history file.
    ///
    /// `$HISTFILE` wins when set and readable; otherwise the file for `shell`
    /// (by basename) is tried, falling back to the other shells' default paths.
    /// Returns an empty [`History`] when nothing readable is found.
    pub fn load_local(shell: Option<&str>) -> History {
        if let Some(path) = std::env::var_os("HISTFILE").filter(|p| !p.is_empty()) {
            let path = PathBuf::from(path);
            if let Ok(bytes) = std::fs::read(&path) {
                let kind = shell_kind(shell).unwrap_or_else(|| detect_kind(&path, &bytes));
                return History::from_raw(parse_bytes(kind, &bytes));
            }
        }

        let mut order: Vec<ShellKind> = Vec::new();
        if let Some(kind) = shell_kind(shell) {
            order.push(kind);
        }
        for kind in [ShellKind::Zsh, ShellKind::Bash, ShellKind::Fish] {
            if !order.contains(&kind) {
                order.push(kind);
            }
        }
        for kind in order {
            if let Some(path) = default_path(kind) {
                if let Ok(bytes) = std::fs::read(&path) {
                    return History::from_raw(parse_bytes(kind, &bytes));
                }
            }
        }
        History::default()
    }

    /// Record a command captured live. Most-recent wins, adjacent duplicates are
    /// collapsed, and the store is capped at [`MAX_ENTRIES`].
    pub fn record(&mut self, cmd: &str, cwd: Option<&str>, ts: Option<u64>, exit: Option<i32>) {
        if cmd.is_empty() {
            return;
        }
        if self.entries.last().map(String::as_str) != Some(cmd) {
            self.entries.push(cmd.to_string());
        }
        if ts.is_some() || exit.is_some() {
            self.meta.insert(cmd.to_string(), EntryMeta { ts, exit });
        }
        if let Some(cwd) = cwd {
            self.cwds
                .entry(cmd.to_string())
                .or_default()
                .insert(cwd.to_string());
        }
        if self.entries.len() > MAX_ENTRIES {
            self.entries.remove(0);
        }
    }

    /// Fold parsed [`Raw`] records into a [`History`], preserving order and
    /// collapsing adjacent duplicates.
    pub(crate) fn from_raw(raw: Vec<Raw>) -> History {
        let mut history = History::default();
        for record in raw {
            let cmd = record.cmd;
            if history.entries.last() != Some(&cmd) {
                history.entries.push(cmd.clone());
            }
            if record.ts.is_some() || record.exit.is_some() {
                history.meta.insert(
                    cmd.clone(),
                    EntryMeta {
                        ts: record.ts,
                        exit: record.exit,
                    },
                );
            }
            if let Some(cwd) = record.cwd {
                history.cwds.entry(cmd).or_default().insert(cwd);
            }
        }
        history
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShellKind {
    Bash,
    Zsh,
    Fish,
}

fn shell_kind(shell: Option<&str>) -> Option<ShellKind> {
    let shell = shell?;
    let base = shell
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(shell)
        .to_ascii_lowercase();
    if base.contains("zsh") {
        Some(ShellKind::Zsh)
    } else if base.contains("fish") {
        Some(ShellKind::Fish)
    } else if base.contains("bash") {
        Some(ShellKind::Bash)
    } else {
        None
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

fn fish_history_path() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|dir| !dir.is_empty()) {
        Some(PathBuf::from(xdg).join("fish").join("fish_history"))
    } else {
        home_dir().map(|home| {
            home.join(".local")
                .join("share")
                .join("fish")
                .join("fish_history")
        })
    }
}

fn default_path(kind: ShellKind) -> Option<PathBuf> {
    match kind {
        ShellKind::Zsh => home_dir().map(|home| home.join(".zsh_history")),
        ShellKind::Bash => home_dir().map(|home| home.join(".bash_history")),
        ShellKind::Fish => fish_history_path(),
    }
}

fn detect_kind(path: &Path, bytes: &[u8]) -> ShellKind {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if name.contains("fish") {
        ShellKind::Fish
    } else if name.contains("zsh") || name == ".zhistory" || is_zsh_extended(bytes) {
        ShellKind::Zsh
    } else {
        ShellKind::Bash
    }
}

fn parse_bytes(kind: ShellKind, bytes: &[u8]) -> Vec<Raw> {
    match kind {
        ShellKind::Bash => parse_bash(&String::from_utf8_lossy(bytes)),
        ShellKind::Fish => parse_fish(&String::from_utf8_lossy(bytes)),
        ShellKind::Zsh => {
            // zsh metafies bytes in `Meta..=Marker` (and NUL) in `$HISTFILE`
            // too, so undo that on the raw bytes *before* decoding to UTF-8.
            let decoded;
            let text = if is_zsh_extended(bytes) {
                decoded = unmetafy(bytes);
                String::from_utf8_lossy(&decoded)
            } else {
                String::from_utf8_lossy(bytes)
            };
            parse_zsh(&text)
        }
    }
}

/// zsh's `unmetafy`: a Meta byte is dropped and the byte after it xor'ed back.
pub(crate) fn unmetafy(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut iter = bytes.iter().copied();
    while let Some(byte) = iter.next() {
        if byte == 0x83 {
            if let Some(next) = iter.next() {
                out.push(next ^ 0x20);
            } else {
                out.push(byte);
            }
        } else {
            out.push(byte);
        }
    }
    out
}

/// Whether the bytes look like zsh extended history (`: <start>:<elapsed>;cmd`).
pub(crate) fn is_zsh_extended(bytes: &[u8]) -> bool {
    bytes
        .split(|&byte| byte == b'\n')
        .any(|line| line.starts_with(b": ") && line.contains(&b';'))
}

fn parse_zsh_extended_line(line: &str) -> Option<(u64, &str)> {
    let rest = line.strip_prefix(": ")?;
    let ts_end = rest.find(':')?;
    let ts = rest[..ts_end].parse::<u64>().ok()?;
    let after_ts = &rest[ts_end + 1..];
    let semi = after_ts.find(';')?;
    let elapsed = &after_ts[..semi];
    if elapsed.is_empty() || !elapsed.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((ts, &after_ts[semi + 1..]))
}

/// Parse bash history: `#<epoch>` lines timestamp the following command.
pub(crate) fn parse_bash(content: &str) -> Vec<Raw> {
    let mut out = Vec::new();
    let mut pending_ts: Option<u64> = None;
    for raw in content.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(rest) = line.strip_prefix('#') {
            if !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()) {
                pending_ts = rest.parse::<u64>().ok();
                continue;
            }
        }
        if line.trim().is_empty() {
            continue;
        }
        let mut record = Raw::bare(line);
        record.ts = pending_ts.take();
        out.push(record);
    }
    out
}

/// Parse zsh history, handling both extended and plain formats.
///
/// `content` must already be decoded to text (metafy undone for extended files
/// by the loader). Extended entries carry `: <start>:<elapsed>;cmd`; entries
/// whose command contains a newline (backslash continuations joined) are
/// skipped so every history item stays single-line.
pub(crate) fn parse_zsh(content: &str) -> Vec<Raw> {
    let mut out = Vec::new();
    if !is_zsh_extended(content.as_bytes()) {
        for raw in content.split('\n') {
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            if !line.trim().is_empty() {
                out.push(Raw::bare(line));
            }
        }
        return out;
    }

    let mut buf = String::new();
    let flush = |logical: &str, out: &mut Vec<Raw>| {
        if let Some((ts, cmd)) = parse_zsh_extended_line(logical) {
            if !cmd.contains('\n') && !cmd.trim().is_empty() {
                let mut record = Raw::bare(cmd);
                record.ts = Some(ts);
                out.push(record);
            }
        }
    };
    for raw in content.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(head) = line.strip_suffix('\\') {
            buf.push_str(head);
            buf.push('\n');
            continue;
        }
        buf.push_str(line);
        let logical = std::mem::take(&mut buf);
        flush(&logical, &mut out);
    }
    if !buf.is_empty() {
        let logical = std::mem::take(&mut buf);
        flush(&logical, &mut out);
    }
    out
}

/// Parse fish history (`fish_history`). It looks like YAML but is read the way
/// fish writes it: a record starts at `- cmd:` in column 0, keys are indented
/// beneath it. Multiline commands (unescaped newline present) are skipped.
pub(crate) fn parse_fish(content: &str) -> Vec<Raw> {
    let mut out = Vec::new();
    let mut pending: Option<Raw> = None;
    let mut skip = false;
    for raw in content.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(cmd) = line.strip_prefix("- cmd:") {
            if let Some(record) = pending.take() {
                if !skip {
                    out.push(record);
                }
            }
            let cmd = unescape_fish(cmd.trim_start());
            skip = cmd.is_empty() || cmd.contains('\n');
            pending = Some(Raw::bare(cmd));
            continue;
        }
        if pending.is_none() {
            continue;
        }
        let Some(key) = line.strip_prefix("  ") else {
            if let Some(record) = pending.take() {
                if !skip {
                    out.push(record);
                }
            }
            skip = false;
            continue;
        };
        if let Some(when) = key.strip_prefix("when:") {
            if let Ok(ts) = when.trim().trim_matches('\'').parse::<u64>() {
                if let Some(record) = pending.as_mut() {
                    record.ts = Some(ts);
                }
            }
        }
    }
    if let Some(record) = pending.take() {
        if !skip {
            out.push(record);
        }
    }
    out
}

/// Reverse fish's two escapes: `\\` is a backslash, `\n` is a newline. A
/// backslash before anything else is not an escape and stays as written.
fn unescape_fish(input: &str) -> String {
    if !input.contains('\\') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        let mut tail = rest[at..].chars();
        tail.next();
        match tail.next() {
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            _ => {
                out.push('\\');
                rest = &rest[at + 1..];
                continue;
            }
        }
        rest = &rest[at + 2..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bash_keeps_order_and_attaches_timestamps() {
        let raw = parse_bash("ls\n#1699999999\ngit status\n");
        let cmds: Vec<_> = raw.iter().map(|r| r.cmd.as_str()).collect();
        assert_eq!(cmds, vec!["ls", "git status"]);
        assert_eq!(raw[0].ts, None);
        assert_eq!(raw[1].ts, Some(1699999999));
    }

    #[test]
    fn zsh_strips_extended_prefix_and_decodes_metafied_cjk() {
        // "echo 你好" 的 UTF-8 在 zsh 里被 metafy（>=0x83 的字节前插 0x83 并异或 0x20）
        let plain = "echo 你好".as_bytes();
        let mut metafied = b": 1699999999:0;".to_vec();
        for &b in plain {
            if (0x83..=0xa2).contains(&b) {
                metafied.push(0x83);
                metafied.push(b ^ 0x20);
            } else {
                metafied.push(b);
            }
        }
        let raw = parse_zsh(&String::from_utf8_lossy(&unmetafy(&metafied)));
        assert_eq!(raw.len(), 1);
        assert_eq!(raw[0].cmd, "echo 你好");
        assert_eq!(raw[0].ts, Some(1699999999));
    }

    #[test]
    fn fish_skips_multiline_and_reads_cmd() {
        let content =
            "- cmd: git status\n  when: 1699999999\n- cmd: echo a\\nb\n  when: 1700000000\n";
        let raw = parse_fish(content);
        assert_eq!(raw.len(), 1, "多行命令被跳过");
        assert_eq!(raw[0].cmd, "git status");
        assert_eq!(raw[0].ts, Some(1699999999));
    }

    #[test]
    fn record_orders_recency_dedups_and_tracks_meta() {
        let mut h = History::default();
        h.record("ls", Some("/a"), Some(1), Some(0));
        h.record("ls", Some("/a"), Some(2), Some(0)); // 相邻重复
        h.record("git status", Some("/b"), Some(3), Some(1));
        assert_eq!(h.entries, vec!["ls", "git status"]);
        assert_eq!(h.meta["git status"].exit, Some(1));
        assert!(h.cwds["ls"].contains("/a"));
    }

    #[test]
    fn unmetafy_roundtrips_bytes() {
        let metafied = [0x83, 0x83u8 ^ 0x20, b'x'];
        assert_eq!(unmetafy(&metafied), vec![0x83, b'x']);
    }
}
