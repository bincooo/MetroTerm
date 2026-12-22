//! Safe, viewport-relative terminal hyperlink detection.
use super::*;

/// An explicitly activated hyperlink and the cells to underline on hover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VtLink {
    pub url: String,
    pub spans: Vec<VtSearchMatch>,
}

/// Only web URLs may leave the terminal; reject userinfo, control and direction overrides.
#[must_use]
pub fn safe_web_url(input: &str) -> Option<String> {
    if input.len() > 2048 || input.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')) { return None; }
    let parsed = url::Url::parse(input).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    Some(parsed.into())
}

impl TerminalSnapshot {
    /// Identify an OSC 8 or text URL under the pointer, across visible soft wraps.
    #[must_use]
    pub fn link_at(&self, col: u16, row: u16) -> Option<VtLink> {
        let row = usize::from(row);
        let clicked_row = self.rows.get(row)?;
        let cell = clicked_row.cells.iter().find(|c| {
            !c.is_wide_spacer
                && c.col <= col
                && col < c.col.saturating_add(u16::from(c.width.max(1)))
        })?;
        let mut first = row;
        while first > 0 && self.rows[first - 1].wrapped {
            first -= 1;
        }
        let mut last = row;
        while last + 1 < self.rows.len() && self.rows[last].wrapped {
            last += 1;
        }
        if let Some(raw_url) = &cell.hyperlink {
            let url = safe_web_url(raw_url)?;
            // Only underline the contiguous occurrence under the pointer, not every
            // unrelated OSC 8 fragment that happens to share the same destination.
            let mut cells = Vec::new();
            for r in first..=last {
                for c in self.rows[r].cells.iter().filter(|c| !c.is_wide_spacer) {
                    if cells.len() >= 65_536 {
                        return None;
                    }
                    cells.push((r, c));
                }
            }
            let at = cells
                .iter()
                .position(|(r, c)| *r == row && c.col == cell.col)?;
            let same = |i: usize| cells[i].1.hyperlink.as_deref() == Some(raw_url.as_ref());
            let mut lo = at;
            let mut hi = at + 1;
            while lo > 0 && same(lo - 1) {
                lo -= 1;
            }
            while hi < cells.len() && same(hi) {
                hi += 1;
            }
            let mut spans: Vec<VtSearchMatch> = Vec::new();
            for (r, c) in &cells[lo..hi] {
                let end = c.col.saturating_add(u16::from(c.width.max(1)));
                if let Some(span) = spans
                    .last_mut()
                    .filter(|s| usize::from(s.row) == *r && s.end_col == c.col)
                {
                    span.end_col = end;
                } else {
                    spans.push(VtSearchMatch {
                        row: *r as u16,
                        start_col: c.col,
                        end_col: end,
                    });
                }
            }
            return Some(VtLink { url, spans });
        }
        let mut text = String::new();
        let mut mapping = Vec::new();
        let mut clicked_byte = None;
        for r in first..=last {
            let begin = text.len();
            if r == row {
                clicked_byte = Some(begin + cell.byte_range.start);
            }
            if text.len().saturating_add(self.rows[r].text.len()) > 65_536 {
                return None;
            }
            text.push_str(&self.rows[r].text);
            mapping.push((r, begin, text.len()));
        }
        let click = clicked_byte?;
        let bytes = text.as_bytes();
        let mut scan = 0;
        while scan < text.len() {
            let tail = &text[scan..];
            let Some(found) = tail.find(['h', 'H']) else {
                break;
            };
            let start = scan + found;
            let after = &bytes[start..];
            let prefix = after
                .get(..7)
                .is_some_and(|s| s.eq_ignore_ascii_case(b"http://"))
                || after
                    .get(..8)
                    .is_some_and(|s| s.eq_ignore_ascii_case(b"https://"));
            if !prefix
                || (start > 0
                    && text[..start]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_alphanumeric() || c == '_'))
            {
                scan = start + 1;
                continue;
            }
            let mut end = start;
            for (offset, c) in text[start..].char_indices() {
                if c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '<' | '>' | '`')
                {
                    break;
                }
                end = start + offset + c.len_utf8();
            }
            // Strip prose punctuation, and closing brackets without matching opens.
            loop {
                let candidate = &text[start..end];
                let Some(c) = candidate.chars().next_back() else {
                    break;
                };
                let remove = matches!(c, '.' | ',' | ';' | ':' | '!' | '?')
                    || match c {
                        ')' => candidate.matches(')').count() > candidate.matches('(').count(),
                        ']' => candidate.matches(']').count() > candidate.matches('[').count(),
                        '}' => candidate.matches('}').count() > candidate.matches('{').count(),
                        _ => false,
                    };
                if !remove {
                    break;
                }
                end -= c.len_utf8();
            }
            if start <= click && click < end {
                if start == 0 && first == 0 && self.rows[0].wrap_continuation {
                    return None; // The visible prefix may be only part of a longer address.
                }
                if end == text.len() && self.rows[last].wrapped && last + 1 == self.rows.len() {
                    return None; // Missing continuation: never launch a truncated address.
                }
                // Do not silently reinterpret a different OSC 8 target as a plain URL.
                for &(r, a, b) in &mapping {
                    if start < b
                        && end > a
                        && self.rows[r].cells.iter().any(|c| {
                            c.byte_range.start + a < end
                                && c.byte_range.end + a > start
                                && c.hyperlink.is_some()
                        })
                    {
                        return None;
                    }
                }
                let url = safe_web_url(&text[start..end])?;
                let spans = mapping
                    .iter()
                    .filter_map(|&(r, a, b)| {
                        let lo = start.max(a);
                        let hi = end.min(b);
                        if lo >= hi {
                            return None;
                        }
                        Some(VtSearchMatch {
                            row: r as u16,
                            start_col: byte_offset_to_col(&self.rows[r].cells, lo - a),
                            end_col: byte_offset_to_end_col(&self.rows[r].cells, hi - a),
                        })
                    })
                    .collect();
                return Some(VtLink { url, spans });
            }
            scan = end.max(start + 1);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_url_validation_rejects_untrusted_schemes_credentials_and_controls() {
        assert_eq!(
            safe_web_url("https://example.org/a?q=1").as_deref(),
            Some("https://example.org/a?q=1")
        );
        for bad in [
            "file:///tmp/x",
            "javascript:alert(1)",
            "https://user:pass@example.org/",
            "https://example.org/\nnext",
            "https://example.org/\u{202e}evil",
            "https://",
            "https://foo bar/",
        ] {
            assert!(safe_web_url(bad).is_none(), "{bad:?}");
        }
        assert!(safe_web_url(&format!("https://example.org/{}", "x".repeat(2048))).is_none());
    }

    #[test]
    fn only_highlights_the_contiguous_osc8_occurrence() {
        let mut emu =
            TerminalEmulator::new(TerminalGridSize::default(), TerminalScheme::dark(), 100)
                .unwrap();
        emu.feed_bytes(b"\x1b]8;;https://example.test/\x1b\\one\x1b]8;;\x1b\\ gap \x1b]8;;https://example.test/\x1b\\two\x1b]8;;\x1b\\");
        let snap = emu.snapshot(true).unwrap();
        assert_eq!(
            snap.link_at(1, 0).unwrap().spans,
            vec![VtSearchMatch {
                row: 0,
                start_col: 0,
                end_col: 3
            }]
        );
        assert_eq!(
            snap.link_at(9, 0).unwrap().spans,
            vec![VtSearchMatch {
                row: 0,
                start_col: 8,
                end_col: 11
            }]
        );
    }

    #[test]
    fn refuses_url_beginning_at_an_unseen_soft_wrap() {
        let mut emu =
            TerminalEmulator::new(TerminalGridSize::default(), TerminalScheme::dark(), 100)
                .unwrap();
        emu.feed_bytes(b"https://example.test/xyz");
        let snap = emu.snapshot(true).unwrap();
        let mut rows = snap.rows.to_vec();
        Arc::make_mut(&mut rows[0]).wrap_continuation = true;
        let mut clipped = (*snap).clone();
        clipped.rows = rows.into();
        assert!(clipped.link_at(3, 0).is_none());
    }

    #[test]
    fn detects_plain_and_osc8_links_and_preserves_wide_wrap_spans() {
        let size = TerminalGridSize {
            cols: 20,
            rows: 5,
            cell_width_px: 8,
            cell_height_px: 18,
        };
        let mut emu = TerminalEmulator::new(size, TerminalScheme::dark(), 100).unwrap();
        emu.feed_bytes("猫 https://example.org/abc).\r\n\x1b]8;;https://safe.example/\x1b\\label\x1b]8;;\x1b\\ \x1b]8;;file:///etc/passwd\x1b\\unsafe\x1b]8;;\x1b\\".as_bytes());
        let snap = emu.snapshot(true).unwrap();
        let plain = snap.link_at(4, 0).unwrap();
        assert_eq!(plain.url, "https://example.org/abc");
        assert_eq!(
            plain.spans,
            vec![
                VtSearchMatch {
                    row: 0,
                    start_col: 3,
                    end_col: 20
                },
                VtSearchMatch {
                    row: 1,
                    start_col: 0,
                    end_col: 6
                }
            ]
        );
        assert_eq!(snap.link_at(1, 1), Some(plain));
        assert_eq!(snap.link_at(1, 2).unwrap().url, "https://safe.example/");
        assert!(snap.link_at(7, 2).is_none());
    }
}
