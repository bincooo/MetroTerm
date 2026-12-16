//! Non-mutating keyword detection, keeping explicit application colors intact.
use super::*;
use regex::Regex;
use std::sync::OnceLock;

pub use metroterm_theme::KeywordKind;

/// Cell range inside a single viewport row; end is exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeywordMatch {
    pub start_col: u16,
    pub end_col: u16,
    pub kind: KeywordKind,
}

// Earlier expressions shield later ones. URL and path matches have no color.
fn rules() -> &'static [(Option<KeywordKind>, Regex)] {
    static RULES: OnceLock<Vec<(Option<KeywordKind>, Regex)>> = OnceLock::new();
    RULES.get_or_init(|| {
        use KeywordKind::*;
        [
            (Some(Prompt), r"^([$❯➜λ])(?: |$)"),
            (Some(Prompt), r"^(?:\([^)\n]{1,40}\) +)?(?:\[[^\]\n]{1,120}\]|PS [A-Za-z]:[^>\n]{0,200}|[A-Za-z]:\\[^>\n]{0,200}|[\w.-]+@[\w.-]+(?:[: ][^\s$#%>]*)?|[\w.]+-\d[\w.]*) ?([$#%>])(?: |$)"),
            (None, r#"(?i)\b(?:https?|ftp|sftp|ssh|wss?|file)://[^\s"'<>`]+"#),
            (None, r"(?:~|\.{1,2})?/[\p{L}\p{N}_.@%+=,~/-]+"),
            (Some(Permission), r"[-dlcbps][-r][-w][-xsS][-r][-w][-xsS][-r][-w][-xtT][.+@]?"),
            (Some(Option), r"(?i)--?[a-z][\w-]*"),
            (Some(Uuid), r"(?i)\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b"),
            (Some(Time), r"\b(?:\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2}(?:[.,]\d+)?)?(?:Z|[+-]\d{2}:?\d{2})?)?|\d{1,2}:\d{2}:\d{2}(?:[.,]\d+)?)\b"),
            (Some(Time), r"\b(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) +\d{1,2}(?: +(?:\d{1,2}:\d{2}(?::\d{2})?|\d{4}))?\b"),
            (Some(Time), r"\b(?:[01]?\d|2[0-3]):[0-5]\d\b"),
            (Some(Address), r"(?i)\b(?:[0-9a-f]{2}[:-]){5}[0-9a-f]{2}\b"),
            (Some(Address), r"\b(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)(?:/\d{1,2})?(?::\d{1,5})?\b"),
            (Some(Address), r"(?i)(?:[0-9a-f]{1,4}:){7}[0-9a-f]{1,4}|(?:[0-9a-f]{1,4}:){1,6}:(?:[0-9a-f]{1,4}(?::[0-9a-f]{1,4}){0,5})?|::1"),
            (Some(Error), r"(?i)\b(?:errors?|err|fail(?:ed|ure|ures|s)?|fatal|panic(?:ked)?|critical|crit|emerg|alert|denied|refused|forbidden|unauthorized|exception|traceback|abort(?:ed)?|unreachable|invalid|cannot|can't|unable|not found|no such file(?: or directory)?|segmentation fault|core dumped|killed|timed out|timeout)\b"),
            (Some(Warning), r"(?i)\b(?:warn(?:ing|ings)?|deprecated|caution|retry(?:ing)?|skipp(?:ed|ing)|degraded)\b"),
            (Some(Success), r"(?i)\b(?:ok|okay|success(?:ful|fully)?|succeeded|passed|done|completed?)\b"),
            (Some(Stopped), r"(?i)\b(?:closed|stopped|terminated|exited|disconnected|shut ?down)\b"),
            (Some(Info), r"(?i)\b(?:info|notice)\b"),
            (Some(Debug), r"(?i)\b(?:debug|trace|verbose)\b"),
            (Some(String), r#""[^"\n]{0,240}"|'[^'\s][^'\n]{0,240}'"#),
            (Some(Number), r"(?i)\b0x[0-9a-f]+\b|[0-9]+(?:\.[0-9]+)*(?:[KMGTP]i?B?|[kKMGTP]|ms|us|µs|ns|s|%|B)?\b"),
            (Some(Bracket), r"[\[\]{}()]"),
            (Some(Bracket), r"-"),
        ].into_iter().map(|(kind, pattern)| (kind, Regex::new(pattern).expect("static highlight pattern"))).collect()
    })
}

impl VtRowSnapshot {
    /// Match visible-row keywords without modifying terminal state. An entire match is
    /// discarded if any covered cell is explicitly colored, inverse, faint or invisible.
    #[must_use]
    pub fn keyword_matches(&self) -> Vec<KeywordMatch> {
        // Remote output is untrusted. Extremely large rows remain unmodified rather
        // than allowing the UI thread to perform unbounded matching or allocations.
        if self.text.len() > 16 * 1024 || self.cells.len() > 4096 {
            return Vec::new();
        }
        let mut taken = vec![false; self.text.len()];
        let mut out = Vec::new();
        for (kind, re) in rules() {
            let mut search_at = 0;
            while let Some(capture) = re.captures_at(&self.text, search_at) {
                let full = capture.get(0).expect("regex match");
                // Static patterns cannot match empty strings; guard against future
                // changes to avoid spinning on untrusted output.
                if full.is_empty() {
                    break;
                }
                search_at = full.end();
                let matched = capture
                    .get(1)
                    .or_else(|| capture.get(0))
                    .expect("regex match");
                let mut range = matched.range();
                if kind.is_none() && self.text[range.clone()].contains("://") {
                    range.end = self.text[range.clone()]
                        .trim_end_matches(|c: char| ".,;:!?)]}".contains(c))
                        .len()
                        + range.start;
                }
                if range.is_empty() {
                    continue;
                }
                let matched_text = &self.text[range.clone()];
                let before = self.text[..range.start].chars().next_back();
                let after = self.text[range.end..].chars().next();
                // Rust regex deliberately has no lookaround. Enforce the upstream
                // boundary guards on the actual capture instead.
                let blocked = match kind {
                    None if matched_text.starts_with('/') => {
                        before.is_some_and(|c| c.is_alphanumeric() || "_.~/-".contains(c))
                    }
                    Some(KeywordKind::Permission) => {
                        before.is_some_and(|c| !c.is_whitespace())
                            || after.is_some_and(|c| !c.is_whitespace())
                    }
                    Some(KeywordKind::Option) => {
                        before.is_some_and(|c| !c.is_whitespace() && !"'\"=".contains(c))
                    }
                    Some(KeywordKind::Number)
                        if !matched_text.to_ascii_lowercase().starts_with("0x") =>
                    {
                        before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.')
                    }
                    Some(KeywordKind::Bracket) if matched_text == "-" => {
                        before.is_some_and(|c| !c.is_whitespace()) || after != Some(' ')
                    }
                    Some(KeywordKind::String) if matched_text.starts_with('\'') => {
                        before.is_some_and(|c| c.is_alphanumeric() || c == '_')
                            || after.is_some_and(|c| c.is_alphanumeric() || c == '_')
                    }
                    Some(KeywordKind::Time)
                        if matched_text.contains(':')
                            && !matched_text.contains('-')
                            && matched_text.len() <= 5 =>
                    {
                        before.is_some_and(|c| c.is_alphanumeric() || c == ':')
                            || after.is_some_and(|c| c.is_alphanumeric() || c == ':')
                    }
                    Some(KeywordKind::Address)
                        if matched_text.contains(':') && !matched_text.contains('.') =>
                    {
                        before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ':')
                            || after.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ':')
                    }
                    _ => false,
                };
                if blocked {
                    // A rejected apostrophe (for example in isn't) can have
                    // consumed the opening quote of a later valid string. Retry
                    // from the next character as the upstream notAfter rule does.
                    // This rule's matches are at most 242 characters long.
                    if *kind == Some(KeywordKind::String) {
                        search_at = range.start + matched_text.chars().next().unwrap().len_utf8();
                    }
                    continue;
                }
                if taken[range.clone()].iter().any(|v| *v) {
                    continue;
                }
                taken[range.clone()].fill(true);
                let Some(kind) = kind else {
                    continue;
                };
                // Refuse partial grapheme matches and any application-owned colors.
                let first = self
                    .cells
                    .iter()
                    .find(|c| !c.is_wide_spacer && c.byte_range.start == range.start);
                let last = self
                    .cells
                    .iter()
                    .find(|c| !c.is_wide_spacer && c.byte_range.end == range.end);
                let (Some(first), Some(last)) = (first, last) else {
                    continue;
                };
                if self.runs.iter().any(|r| {
                    r.byte_range.start < range.end
                        && r.byte_range.end > range.start
                        && (!r.default_colors || r.hyperlink.is_some())
                }) {
                    continue;
                }
                out.push(KeywordMatch {
                    start_col: first.col,
                    end_col: last.col.saturating_add(u16::from(last.width.max(1))),
                    kind: *kind,
                });
                if out.len() >= 1024 {
                    out.sort_by_key(|m| m.start_col);
                    return out;
                }
            }
        }
        out.sort_by_key(|m| m.start_col);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_untrusted_row_is_left_untouched() {
        let row = VtRowSnapshot {
            text: Arc::from("ERROR ".repeat(3000)),
            ..VtRowSnapshot::default()
        };
        assert!(row.keyword_matches().is_empty());
    }

    #[test]
    fn recognizes_windows_prompts_dates_ipv6_and_boundaries() {
        let mut emu = TerminalEmulator::new(
            TerminalGridSize {
                cols: 160,
                rows: 5,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            TerminalScheme::dark(),
            100,
        )
        .unwrap();
        emu.feed_bytes(b"PS C:\\Users\\test> run\r\nJan 12 15:30 ::1 2001:db8::1 255.255.255.255 999.999.999.999\r\n-ww-r--r--x --help \"--quiet\"  - next");
        let snap = emu.snapshot(true).unwrap();
        let text_for = |row: &VtRowSnapshot, hit: KeywordMatch| {
            let first = row
                .cells
                .iter()
                .find(|c| !c.is_wide_spacer && c.col == hit.start_col)
                .unwrap()
                .byte_range
                .start;
            let last = row
                .cells
                .iter()
                .find(|c| !c.is_wide_spacer && c.col + u16::from(c.width.max(1)) == hit.end_col)
                .unwrap()
                .byte_range
                .end;
            row.text[first..last].to_owned()
        };
        let row = &snap.rows[0];
        assert!(
            row.keyword_matches()
                .iter()
                .any(|m| m.kind == KeywordKind::Prompt && text_for(row, *m) == ">")
        );
        let row = &snap.rows[1];
        let marks: Vec<_> = row
            .keyword_matches()
            .iter()
            .map(|m| (text_for(row, *m), m.kind))
            .collect();
        for expected in [
            ("Jan 12 15:30", KeywordKind::Time),
            ("::1", KeywordKind::Address),
            ("2001:db8::1", KeywordKind::Address),
            ("255.255.255.255", KeywordKind::Address),
        ] {
            assert!(
                marks
                    .iter()
                    .any(|(text, kind)| text == expected.0 && *kind == expected.1),
                "missing {expected:?} in {marks:?}"
            );
        }
        assert!(
            !marks
                .iter()
                .any(|(text, kind)| text.contains("999") && *kind == KeywordKind::Address)
        );
        let row = &snap.rows[2];
        let marks: Vec<_> = row
            .keyword_matches()
            .iter()
            .map(|m| (text_for(row, *m), m.kind))
            .collect();
        assert!(
            marks
                .iter()
                .any(|(text, kind)| text == "--quiet" && *kind == KeywordKind::Option)
        );
        assert!(
            marks
                .iter()
                .any(|(text, kind)| text == "-" && *kind == KeywordKind::Bracket)
        );
    }

    #[test]
    fn short_times_in_file_list_are_green_without_misclassifying_ipv6() {
        let mut emu = TerminalEmulator::new(
            TerminalGridSize {
                cols: 120,
                rows: 4,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            TerminalScheme::dark(),
            10,
        )
        .unwrap();
        emu.feed_bytes(
            "1 root root 8 11月 29 05:53 file\r\nJan 12 15:30 2001:12:34::1 25:99".as_bytes(),
        );
        let snap = emu.snapshot(true).unwrap();
        let hit_text = |row: &VtRowSnapshot, hit: &KeywordMatch| {
            let first = row
                .cells
                .iter()
                .find(|c| !c.is_wide_spacer && c.col == hit.start_col)
                .unwrap()
                .byte_range
                .start;
            let last = row
                .cells
                .iter()
                .find(|c| !c.is_wide_spacer && c.col + u16::from(c.width.max(1)) == hit.end_col)
                .unwrap()
                .byte_range
                .end;
            row.text[first..last].to_owned()
        };
        let row = &snap.rows[0];
        let marks: Vec<_> = row
            .keyword_matches()
            .iter()
            .map(|hit| (hit_text(row, hit), hit.kind))
            .collect();
        assert!(
            marks.contains(&("05:53".into(), KeywordKind::Time)),
            "{marks:?}"
        );
        assert!(
            marks.contains(&("29".into(), KeywordKind::Number)),
            "{marks:?}"
        );
        let row = &snap.rows[1];
        let marks: Vec<_> = row
            .keyword_matches()
            .iter()
            .map(|hit| (hit_text(row, hit), hit.kind))
            .collect();
        assert!(
            marks.contains(&("Jan 12 15:30".into(), KeywordKind::Time)),
            "{marks:?}"
        );
        assert!(
            marks.contains(&("2001:12:34::1".into(), KeywordKind::Address)),
            "{marks:?}"
        );
        assert!(
            !marks
                .iter()
                .any(|(s, kind)| s == "25:99" && *kind == KeywordKind::Time),
            "{marks:?}"
        );
    }

    #[test]
    fn rejected_apostrophe_does_not_consume_later_quoted_strings() {
        let mut emu = TerminalEmulator::new(
            TerminalGridSize {
                cols: 80,
                rows: 2,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            TerminalScheme::dark(),
            100,
        )
        .unwrap();
        emu.feed_bytes(b"isn't 'hello' can't 'world'");
        let snap = emu.snapshot(true).unwrap();
        let row = &snap.rows[0];
        let strings: Vec<_> = row
            .keyword_matches()
            .iter()
            .filter(|m| m.kind == KeywordKind::String)
            .map(|m| {
                let a = row
                    .cells
                    .iter()
                    .find(|c| !c.is_wide_spacer && c.col == m.start_col)
                    .unwrap()
                    .byte_range
                    .start;
                let b = row
                    .cells
                    .iter()
                    .find(|c| !c.is_wide_spacer && c.col + u16::from(c.width.max(1)) == m.end_col)
                    .unwrap()
                    .byte_range
                    .end;
                &row.text[a..b]
            })
            .collect();
        assert_eq!(strings, ["'hello'", "'world'"]);
    }

    #[test]
    fn adjacent_separators_options_and_numeric_boundaries() {
        let mut emu = TerminalEmulator::new(
            TerminalGridSize {
                cols: 100,
                rows: 2,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            TerminalScheme::dark(),
            100,
        )
        .unwrap();
        emu.feed_bytes(b"- - --one=--two .123 5k 123 https://host.test/error. ERROR");
        let snap = emu.snapshot(true).unwrap();
        let row = &snap.rows[0];
        let marks: Vec<_> = row
            .keyword_matches()
            .iter()
            .map(|m| {
                let start = row
                    .cells
                    .iter()
                    .find(|c| !c.is_wide_spacer && c.col == m.start_col)
                    .unwrap()
                    .byte_range
                    .start;
                let end = row
                    .cells
                    .iter()
                    .find(|c| !c.is_wide_spacer && c.col + u16::from(c.width.max(1)) == m.end_col)
                    .unwrap()
                    .byte_range
                    .end;
                (&row.text[start..end], m.kind)
            })
            .collect();
        assert_eq!(
            marks
                .iter()
                .filter(|(s, k)| *s == "-" && *k == KeywordKind::Bracket)
                .count(),
            2,
            "{marks:?}"
        );
        for expected in [
            ("--one", KeywordKind::Option),
            ("--two", KeywordKind::Option),
            ("5k", KeywordKind::Number),
            ("123", KeywordKind::Number),
            ("ERROR", KeywordKind::Error),
        ] {
            assert!(marks.contains(&expected), "missing {expected:?}: {marks:?}");
        }
        assert_eq!(
            marks
                .iter()
                .filter(|(s, k)| *s == "123" && *k == KeywordKind::Number)
                .count(),
            1,
            "{marks:?}"
        );
    }

    #[test]
    fn keywords_preserve_sgr_and_shield_links_paths_and_graphemes() {
        let mut emu = TerminalEmulator::new(
            TerminalGridSize {
                cols: 160,
                rows: 3,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            TerminalScheme::dark(),
            100,
        )
        .unwrap();
        emu.feed_bytes(b"ERROR \x1b[31mERROR\x1b[0m warning http://example.test/error /tmp/error 12:34:56 success 123");
        let snap = emu.snapshot(true).unwrap();
        let row = &snap.rows[0];
        let marks = row.keyword_matches();
        let text_for = |m: &KeywordMatch| {
            let a = row
                .cells
                .iter()
                .find(|c| c.col == m.start_col)
                .unwrap()
                .byte_range
                .start;
            let b = row
                .cells
                .iter()
                .find(|c| c.col + u16::from(c.width.max(1)) == m.end_col && !c.is_wide_spacer)
                .unwrap()
                .byte_range
                .end;
            row.text[a..b].to_owned()
        };
        let text: Vec<_> = marks.iter().map(|m| (text_for(m), m.kind)).collect();
        assert_eq!(
            text,
            vec![
                ("ERROR".into(), KeywordKind::Error),
                ("warning".into(), KeywordKind::Warning),
                ("12:34:56".into(), KeywordKind::Time),
                ("success".into(), KeywordKind::Success),
                ("123".into(), KeywordKind::Number)
            ]
        );
    }
}
