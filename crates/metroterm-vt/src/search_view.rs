//! Engine-independent search results and visible selection matching.
use super::*;

/// Search state copied into a terminal frame. Spans are viewport-relative and end-exclusive.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VtSearchState {
    pub query: Arc<str>,
    pub total: usize,
    /// Native ordering is newest to oldest.
    pub selected: Option<usize>,
    pub pending: bool,
    pub failed: bool,
    pub visible: Vec<VtSearchMatch>,
    pub active: Vec<VtSearchMatch>,
}

impl TerminalSnapshot {
    /// Exact, non-overlapping same-selection marks on visible logical lines, capped at 600.
    /// Joins soft wraps and returns one span per visible row.
    #[must_use]
    pub fn other_selection_matches(
        &self,
        needle: &str,
        start: (u16, u16),
        end: (u16, u16),
    ) -> Vec<VtSearchMatch> {
        let ((c0, r0), (c1, r1)) = normalize_selection(start, end);
        self.selection_matches(needle)
            .into_iter()
            .filter(|hit| {
                if hit.row < r0 || hit.row > r1 {
                    return true;
                }
                let selected_start = if hit.row == r0 { c0 } else { 0 };
                let selected_end = if hit.row == r1 {
                    c1.saturating_add(1)
                } else {
                    self.size.cols
                };
                hit.end_col <= selected_start || hit.start_col >= selected_end
            })
            .collect()
    }

    #[must_use]
    pub fn selection_matches(&self, needle: &str) -> Vec<VtSearchMatch> {
        if needle.trim().is_empty() || needle.contains(['\r', '\n']) || needle.chars().count() > 256
        {
            return Vec::new();
        }
        let mut result = Vec::new();
        let mut row_index = 0;
        let mut count = 0;
        while row_index < self.rows.len() && count < 600 {
            let mut text = String::new();
            let mut mapping = Vec::new();
            loop {
                let row = &self.rows[row_index];
                let begin = text.len();
                text.push_str(&row.text);
                mapping.push((row_index, begin, text.len()));
                row_index += 1;
                if !row.wrapped || row_index >= self.rows.len() {
                    break;
                }
            }
            let mut from = 0;
            while from < text.len() && count < 600 {
                let Some(relative) = text[from..].find(needle) else {
                    break;
                };
                let start = from + relative;
                let end = start + needle.len();
                for &(row, a, b) in &mapping {
                    let first = start.max(a);
                    let last = end.min(b);
                    if first >= last {
                        continue;
                    }
                    let cells = &self.rows[row].cells;
                    let start_col = byte_offset_to_col(cells, first - a);
                    let end_col =
                        byte_offset_to_end_col(cells, last - a).max(start_col.saturating_add(1));
                    result.push(VtSearchMatch {
                        row: row as u16,
                        start_col,
                        end_col,
                    });
                }
                count += 1;
                from = end;
            }
        }
        result
    }
}
