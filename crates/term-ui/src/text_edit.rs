//! Unicode-safe text navigation and editing shared by native input controls.
use gpui::{App, ClipboardItem, Div, Hsla, Keystroke, ParentElement, Styled, div};
use std::ops::Range;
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

/// `anchor` and `cursor` snapped back onto character boundaries of `text`.
pub fn clamp_selection(text: &str, anchor: usize, cursor: usize) -> (usize, usize) {
    (floor_boundary(text, anchor), floor_boundary(text, cursor))
}

/// Start of the line holding `cursor`.
pub fn line_start(text: &str, cursor: usize) -> usize {
    text[..floor_boundary(text, cursor)]
        .rfind('\n')
        .map_or(0, |i| i + 1)
}

/// End of the line holding `cursor`, before its line break.
pub fn line_end(text: &str, cursor: usize) -> usize {
    let cursor = floor_boundary(text, cursor);
    text[cursor..].find('\n').map_or(text.len(), |i| cursor + i)
}

/// Byte offset of the UTF-16 offset reported by platform text input.
pub fn utf16_to_byte(text: &str, offset: usize) -> usize {
    let mut units = 0;
    for (byte, ch) in text.char_indices() {
        if units + ch.len_utf16() > offset {
            return byte;
        }
        units += ch.len_utf16();
    }
    text.len()
}

/// UTF-16 offset of the byte offset `offset`, as platform text input expects.
pub fn byte_to_utf16(text: &str, offset: usize) -> usize {
    text[..floor_boundary(text, offset)].encode_utf16().count()
}

/// Byte range of a UTF-16 range reported by platform text input.
pub fn utf16_range(text: &str, range: Range<usize>) -> Range<usize> {
    let start = utf16_to_byte(text, range.start);
    let end = utf16_to_byte(text, range.end).max(start);
    start..end
}

/// Keyboard edits on a text field's value and selection. Offsets are UTF-8
/// bytes; the selection runs between `anchor` and `cursor` in either order.
pub struct TextEdit<'a> {
    pub text: &'a mut String,
    pub anchor: &'a mut usize,
    pub cursor: &'a mut usize,
}

impl<'a> TextEdit<'a> {
    /// Snaps both offsets back onto character boundaries of `text`.
    pub fn new(text: &'a mut String, anchor: &'a mut usize, cursor: &'a mut usize) -> Self {
        *anchor = floor_boundary(text, *anchor);
        *cursor = floor_boundary(text, *cursor);
        Self {
            text,
            anchor,
            cursor,
        }
    }

    pub fn selection(&self) -> Range<usize> {
        (*self.anchor).min(*self.cursor)..(*self.anchor).max(*self.cursor)
    }

    pub fn select_all(&mut self) {
        *self.anchor = 0;
        *self.cursor = self.text.len();
    }

    /// Moves the caret to `offset`, keeping the anchor when `extend` (Shift) is held.
    pub fn move_to(&mut self, offset: usize, extend: bool) {
        if !extend {
            *self.anchor = offset;
        }
        *self.cursor = offset;
    }

    /// Left arrow: by grapheme or `by_word`; an unextended selection collapses to its start.
    pub fn move_left(&mut self, extend: bool, by_word: bool) {
        let selection = self.selection();
        let next = if !selection.is_empty() && !extend {
            selection.start
        } else if by_word {
            previous_word(self.text, *self.cursor)
        } else {
            previous_grapheme(self.text, *self.cursor)
        };
        self.move_to(next, extend);
    }

    /// Right arrow: by grapheme or `by_word`; an unextended selection collapses to its end.
    pub fn move_right(&mut self, extend: bool, by_word: bool) {
        let selection = self.selection();
        let next = if !selection.is_empty() && !extend {
            selection.end
        } else if by_word {
            next_word(self.text, *self.cursor)
        } else {
            next_grapheme(self.text, *self.cursor)
        };
        self.move_to(next, extend);
    }

    /// Copies the selection to the clipboard, removing it when `cut`.
    pub fn copy(&mut self, cut: bool, cx: &mut App) {
        let selection = self.selection();
        if selection.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(self.text[selection].to_string()));
        if cut {
            self.insert("");
        }
    }

    /// Replaces the selection with `value` and places the caret after it.
    pub fn insert(&mut self, value: &str) {
        let selection = self.selection();
        let caret = selection.start + value.len();
        self.text.replace_range(selection, value);
        self.move_to(caret, false);
    }

    /// Backspace, or Delete when `forward`; removes the selection if there is one.
    pub fn delete(&mut self, forward: bool, by_word: bool) {
        let selection = self.selection();
        let cursor = *self.cursor;
        let range = if !selection.is_empty() {
            selection
        } else if forward {
            let end = if by_word {
                next_word(self.text, cursor)
            } else {
                next_grapheme(self.text, cursor)
            };
            cursor..end
        } else {
            let start = if by_word {
                previous_word(self.text, cursor)
            } else {
                previous_grapheme(self.text, cursor)
            };
            start..cursor
        };
        self.move_to(range.start, false);
        self.text.replace_range(range, "");
    }

    /// Editing keys of a single-line field: select all, copy, cut, caret
    /// movement, typing, paste (up to the first line break) and deletion.
    pub fn apply_single_line_key(&mut self, ks: &Keystroke, cx: &mut App) {
        let command = ks.modifiers.control || ks.modifiers.platform;
        let shift = ks.modifiers.shift;
        match ks.key.to_ascii_lowercase().as_str() {
            "a" if command => self.select_all(),
            name @ ("c" | "x") if command => self.copy(name == "x", cx),
            "left" | "arrowleft" => self.move_left(shift, command),
            "right" | "arrowright" => self.move_right(shift, command),
            "home" => self.move_to(0, shift),
            "end" => self.move_to(self.text.len(), shift),
            name => {
                let replacement = if command && name == "v" {
                    cx.read_from_clipboard().and_then(|item| item.text())
                } else if !command && !ks.modifiers.alt {
                    ks.key_char.clone()
                } else {
                    None
                };
                if let Some(value) = replacement {
                    self.insert(value.lines().next().unwrap_or(""));
                } else if name == "backspace" || name == "delete" {
                    self.delete(name == "delete", command);
                }
            }
        }
    }
}

/// Selection of a field after [`commit_ime_edit`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImeEdit {
    pub anchor: usize,
    pub cursor: usize,
    /// Text still being composed.
    pub marked: Option<Range<usize>>,
}

/// Byte range a platform edit replaces: the range it names, else the text
/// being composed, else the selection.
pub fn ime_replacement_range(
    text: &str,
    range_utf16: Option<Range<usize>>,
    marked: Option<Range<usize>>,
    (anchor, cursor): (usize, usize),
) -> Range<usize> {
    range_utf16
        .map(|range| utf16_range(text, range))
        .or(marked)
        .unwrap_or(anchor.min(cursor)..anchor.max(cursor))
}

/// Replaces `replace` with `insert` and returns the resulting selection, or
/// `None` (leaving `text` unchanged) when `replace` does not fit `text`.
/// `new_selection` is relative to `insert`, in UTF-16; `mark` keeps `insert`
/// marked as being composed.
pub fn commit_ime_edit(
    text: &mut String,
    replace: Range<usize>,
    insert: &str,
    mark: bool,
    new_selection: Option<Range<usize>>,
) -> Option<ImeEdit> {
    let start = replace.start;
    if replace.end > text.len()
        || !text.is_char_boundary(replace.start)
        || !text.is_char_boundary(replace.end)
    {
        return None;
    }
    text.replace_range(replace, insert);
    let offset = |utf16: Option<usize>| {
        start + utf16.map_or(insert.len(), |offset| utf16_to_byte(insert, offset))
    };
    Some(ImeEdit {
        anchor: offset(new_selection.as_ref().map(|range| range.start)),
        cursor: offset(new_selection.as_ref().map(|range| range.end)),
        marked: (mark && !insert.is_empty()).then(|| start..start + insert.len()),
    })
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
    #[test]
    fn utf16_offsets_do_not_split_multibyte_characters() {
        let s = "a中😀b";
        assert_eq!(utf16_to_byte(s, 1), 1);
        assert_eq!(utf16_to_byte(s, 2), 4);
        assert_eq!(utf16_to_byte(s, 3), 4);
        assert_eq!(utf16_to_byte(s, 4), 8);
        assert_eq!(byte_to_utf16(s, 3), 1);
        assert_eq!(&s[utf16_range(s, 1..4)], "中😀");
    }
    #[test]
    fn edits_replace_and_delete_around_the_selection() {
        let (mut text, mut anchor, mut cursor) = ("héllo".to_owned(), 2, 2);
        let mut edit = TextEdit::new(&mut text, &mut anchor, &mut cursor);
        assert_eq!(edit.selection(), 1..1);
        edit.move_right(true, false);
        assert_eq!(edit.selection(), 1..3);
        edit.insert("e");
        assert_eq!((edit.text.as_str(), edit.selection()), ("hello", 2..2));
        edit.delete(false, false);
        edit.delete(true, false);
        assert_eq!((text.as_str(), anchor, cursor), ("hlo", 1, 1));
    }
    #[test]
    fn ime_edits_keep_the_marked_text_and_reject_stale_ranges() {
        let mut text = "ab".to_owned();
        let replace = ime_replacement_range(&text, None, None, (1, 1));
        let edit = commit_ime_edit(&mut text, replace, "猫x", true, Some(0..1));
        assert_eq!(text, "a猫xb");
        assert_eq!(
            edit,
            Some(ImeEdit {
                anchor: 1,
                cursor: 4,
                marked: Some(1..5),
            })
        );
        assert_eq!(commit_ime_edit(&mut text, 2..3, "", false, None), None);
        assert_eq!(text, "a猫xb");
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
