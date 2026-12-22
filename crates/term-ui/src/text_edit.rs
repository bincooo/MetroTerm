//! Unicode-safe text navigation shared by native input controls.
use gpui::{Div, Hsla, ParentElement, Styled, div};
use unicode_segmentation::UnicodeSegmentation;

/// Previous extended grapheme boundary (indices are UTF-8 byte offsets).
pub fn previous_grapheme(text: &str, cursor: usize) -> usize {
    let cursor = floor_boundary(text, cursor);
    text[..cursor]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(i, _)| i)
}

/// Next extended grapheme boundary.
pub fn next_grapheme(text: &str, cursor: usize) -> usize {
    let cursor = floor_boundary(text, cursor);
    cursor + text[cursor..].graphemes(true).next().map_or(0, str::len)
}

fn floor_boundary(text: &str, cursor: usize) -> usize {
    let mut cursor = cursor.min(text.len());
    while !text.is_char_boundary(cursor) {
        cursor -= 1;
    }
    cursor
}

/// Previous Unicode word/punctuation segment, skipping intervening whitespace.
pub fn previous_word(text: &str, cursor: usize) -> usize {
    let cursor = floor_boundary(text, cursor);
    let trimmed = text[..cursor].trim_end_matches(char::is_whitespace);
    trimmed
        .split_word_bound_indices()
        .next_back()
        .map_or(0, |(i, _)| i)
}

/// End of the next Unicode word/punctuation segment, skipping following whitespace.
pub fn next_word(text: &str, cursor: usize) -> usize {
    let cursor = floor_boundary(text, cursor);
    let suffix = &text[cursor..];
    let mut iter = suffix.split_word_bounds();
    let first = iter.next().unwrap_or("");
    let mut end = cursor + first.len();
    if first.chars().all(char::is_whitespace) {
        end += iter.next().map_or(0, str::len);
    }
    while let Some(ch) = text[end..].chars().next() {
        if !ch.is_whitespace() {
            break;
        }
        end += ch.len_utf8();
    }
    end
}

/// Colors used by [`render_editable_text`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditableTextColors {
    pub text: Hsla,
    pub caret: Hsla,
    pub selection: Hsla,
    pub placeholder: Hsla,
}

/// Render a single-line editable text value: while focused and showing the
/// live text, draw the selection/caret via the shared form text painter;
/// otherwise render the supplied display value (placeholder/translated text).
pub fn render_editable_text(
    text: &str,
    display: &str,
    focused: bool,
    cursor: usize,
    selection: Option<(usize, usize)>,
    caret_visible: bool,
    colors: EditableTextColors,
) -> Div {
    if !focused || text != display {
        let result = div().child(display.to_string());
        return if text.is_empty() && !display.is_empty() {
            result.text_color(colors.placeholder)
        } else {
            result
        };
    }
    crate::render_form_text(
        text.to_string(),
        cursor,
        selection,
        caret_visible,
        colors.text,
        colors.caret,
        colors.selection,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grapheme_navigation_does_not_split_combining_or_emoji_sequences() {
        let s = "a👩‍💻e\u{301}猫";
        let emoji_end = "a👩‍💻".len();
        assert_eq!(next_grapheme(s, 1), emoji_end);
        assert_eq!(previous_grapheme(s, emoji_end), 1);
        assert_eq!(next_grapheme(s, emoji_end), "a👩‍💻e\u{301}".len());
        assert_eq!(previous_grapheme(s, s.len()), s.len() - "猫".len());
    }
    #[test]
    fn word_navigation_skips_whitespace_and_keeps_utf8_boundaries() {
        let s = "one  猫 two";
        assert_eq!(next_word(s, 0), 5);
        assert_eq!(previous_word(s, s.len()), "one  猫 ".len());
        assert_eq!(previous_word(s, "one  猫 ".len()), 5);
    }
}

#[cfg(test)]
mod editable_text_tests {
    use super::*;
    use term_theme::{MetroTheme, MetroThemeMode};

    fn colors() -> EditableTextColors {
        let ui = MetroTheme::for_mode(MetroThemeMode::Dark).ui;
        EditableTextColors {
            text: crate::to_hsla(ui.ink),
            caret: crate::to_hsla(ui.caret),
            selection: crate::to_hsla(ui.control_focus),
            placeholder: crate::to_hsla(ui.placeholder),
        }
    }

    #[test]
    fn editable_text_uses_placeholder_color_when_empty_and_unfocused() {
        let colors = colors();
        let mut view = render_editable_text("", "Filter sessions", false, 0, None, false, colors);
        assert_eq!(view.style().text.color, Some(colors.placeholder));
    }

    #[test]
    fn editable_text_renders_live_value_when_focused() {
        let colors = colors();
        let mut view = render_editable_text("abc", "abc", true, 3, Some((0, 3)), true, colors);
        assert_eq!(view.style().text.color, Some(colors.text));
    }
}
