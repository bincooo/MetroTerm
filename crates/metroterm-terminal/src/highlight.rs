//! View-only highlighting: never rewrite the VT buffer or explicit application colors.
use metroterm_theme::MetroThemeMode;
use metroterm_vt::{VtRowSnapshot, VtStyleRun};

pub(super) fn colored_runs(row: &VtRowSnapshot, theme: MetroThemeMode) -> Vec<VtStyleRun> {
    let matches = row.keyword_matches();
    if matches.is_empty() {
        return row.runs.to_vec();
    }
    let mut out: Vec<VtStyleRun> = Vec::new();
    let mut run_idx = 0;
    let mut match_idx = 0;
    for cell in row.cells.iter().filter(|c| !c.is_wide_spacer) {
        while run_idx < row.runs.len() && row.runs[run_idx].col_range.end <= cell.col {
            run_idx += 1;
        }
        while match_idx < matches.len() && matches[match_idx].end_col <= cell.col {
            match_idx += 1;
        }
        let Some(run) = row
            .runs
            .get(run_idx)
            .filter(|r| r.col_range.contains(&cell.col))
        else {
            continue;
        };
        let mut next = run.clone();
        next.byte_range = cell.byte_range.clone();
        next.col_range = cell.col..cell.col.saturating_add(u16::from(cell.width.max(1)));
        if let Some(hit) = matches
            .get(match_idx)
            .filter(|m| m.start_col <= cell.col && cell.col < m.end_col)
        {
            next.fg = theme.keyword_color(hit.kind);
        }
        if let Some(prev) = out.last_mut().filter(|p| {
            p.byte_range.end == next.byte_range.start
                && p.col_range.end == next.col_range.start
                && p.fg == next.fg
                && p.bg == next.bg
                && p.default_colors == next.default_colors
                && p.attrs == next.attrs
                && p.underline == next.underline
                && p.underline_color == next.underline_color
                && p.hyperlink == next.hyperlink
        }) {
            prev.byte_range.end = next.byte_range.end;
            prev.col_range.end = next.col_range.end;
        } else {
            out.push(next);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use metroterm_theme::{KeywordKind, TerminalScheme};
    use metroterm_vt::{TerminalEmulator, TerminalGridSize};
    #[test]
    fn shell_listing_matches_reference_and_preserves_explicit_file_colors() {
        let scheme = TerminalScheme::dark();
        let mut emu = TerminalEmulator::new(
            TerminalGridSize {
                cols: 100,
                rows: 3,
                cell_width_px: 8,
                cell_height_px: 18,
            },
            scheme.clone(),
            10,
        )
        .unwrap();
        emu.feed_bytes(
            "1 root root 8 11月 29 05:53 \u{1b}[1;36mlink\u{1b}[0m -> \u{1b}[1;32mprogram\u{1b}[0m"
                .as_bytes(),
        );
        let snapshot = emu.snapshot(true).unwrap();
        let row = &snapshot.rows[0];
        let runs = colored_runs(row, MetroThemeMode::Dark);
        let at = |text: &str| {
            let offset = row.text.find(text).unwrap();
            runs.iter()
                .find(|r| r.byte_range.contains(&offset))
                .unwrap()
                .fg
        };
        assert_eq!(at("root"), scheme.foreground);
        assert_eq!(at("29"), metroterm_theme::ColorRgba::rgb(0xae81ff));
        assert_eq!(at("05:53"), metroterm_theme::ColorRgba::rgb(0xa6e22e));
        assert_eq!(at("link"), metroterm_theme::ColorRgba::rgb(0x66d9ef));
        assert_eq!(at("program"), metroterm_theme::ColorRgba::rgb(0xa6e22e));
        assert_eq!(
            row.text.trim_end(),
            "1 root root 8 11月 29 05:53 link -> program"
        );
    }

    #[test]
    fn colors_only_default_cells_and_follows_theme_without_mutating_snapshot() {
        let mut emu =
            TerminalEmulator::new(TerminalGridSize::default(), TerminalScheme::dark(), 50).unwrap();
        emu.feed_bytes(b"ERROR \x1b[31mERROR\x1b[0m warning");
        let snap = emu.snapshot(true).unwrap();
        let row = &snap.rows[0];
        for mode in [
            MetroThemeMode::Dark,
            MetroThemeMode::Light,
            MetroThemeMode::Gold,
        ] {
            let runs = colored_runs(row, mode);
            let at = |col| runs.iter().find(|r| r.col_range.contains(&col)).unwrap().fg;
            assert_eq!(at(0), mode.keyword_color(KeywordKind::Error));
            assert_eq!(at(6), TerminalScheme::dark().ansi[1]);
            assert_eq!(at(12), mode.keyword_color(KeywordKind::Warning));
        }
        assert_eq!(
            row.runs
                .iter()
                .find(|r| r.col_range.contains(&0))
                .unwrap()
                .fg,
            TerminalScheme::dark().foreground
        );
    }
}
