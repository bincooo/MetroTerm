//! Unicode-safe text navigation shared by native input controls.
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
