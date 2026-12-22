//! Keyboard and IME editing for Files panel inputs (path, search, operation).
use crate::Panel;
use crate::state::{FilerOperation, FilesField};
use crate::view::FilerAction;
use gpui::{
    Bounds, Context, EntityInputHandler, KeyDownEvent, Keystroke, Pixels, UTF16Selection, Window,
    point, px, size,
};
use std::ops::Range;

fn utf16_to_byte(text: &str, offset: usize) -> usize {
    let mut units = 0;
    for (byte, ch) in text.char_indices() {
        if units + ch.len_utf16() > offset {
            return byte;
        }
        units += ch.len_utf16();
    }
    text.len()
}

fn byte_to_utf16(text: &str, offset: usize) -> usize {
    let mut end = offset.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].encode_utf16().count()
}

fn utf16_range(text: &str, range: Range<usize>) -> Range<usize> {
    let start = utf16_to_byte(text, range.start);
    let end = utf16_to_byte(text, range.end).max(start);
    start..end
}

impl Panel {
    pub(crate) fn field_text(&self) -> Option<&str> {
        match self.active_field {
            FilesField::Path => Some(self.state.path_draft.as_str()),
            FilesField::Search => Some(self.state.filer.search_query.as_str()),
            FilesField::Operation => Some(self.state.operation_text.as_str()),
            FilesField::None => None,
        }
    }

    fn field_text_mut(&mut self) -> Option<&mut String> {
        match self.active_field {
            FilesField::Path => Some(&mut self.state.path_draft),
            FilesField::Search => Some(&mut self.state.filer.search_query),
            FilesField::Operation => Some(&mut self.state.operation_text),
            FilesField::None => None,
        }
    }

    pub(crate) fn edit_selection(&self, text: &str) -> (usize, usize) {
        let clamp = |n: usize| {
            let mut n = n.min(text.len());
            while !text.is_char_boundary(n) {
                n -= 1;
            }
            n
        };
        (clamp(self.edit_anchor), clamp(self.edit_cursor))
    }

    fn ime_marked_utf16(&self) -> Option<Range<usize>> {
        let text = self.field_text()?;
        let range = self.ime_marked.as_ref()?;
        Some(byte_to_utf16(text, range.start)..byte_to_utf16(text, range.end))
    }

    fn ime_replace(
        &mut self,
        range: Option<Range<usize>>,
        replacement: &str,
        marked: bool,
        new_selection: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = self.field_text().map(str::to_owned) else {
            return;
        };
        let (anchor, cursor) = self.edit_selection(&current);
        let replace = range
            .map(|r| utf16_range(&current, r))
            .or_else(|| self.ime_marked.clone())
            .unwrap_or(anchor.min(cursor)..anchor.max(cursor));
        let clean = replacement.lines().next().unwrap_or("").to_string();
        let start = replace.start;
        let Some(text) = self.field_text_mut() else {
            return;
        };
        if replace.end > text.len()
            || !text.is_char_boundary(replace.start)
            || !text.is_char_boundary(replace.end)
        {
            return;
        }
        text.replace_range(replace, &clean);
        let new_cursor = start
            + new_selection
                .as_ref()
                .map_or(clean.len(), |r| utf16_to_byte(&clean, r.end));
        let new_anchor = start
            + new_selection
                .as_ref()
                .map_or(clean.len(), |r| utf16_to_byte(&clean, r.start));
        self.edit_anchor = new_anchor;
        self.edit_cursor = new_cursor;
        self.ime_marked = if marked && !clean.is_empty() {
            Some(start..start + clean.len())
        } else {
            None
        };
        self.caret_on = true;
        cx.notify();
    }

    pub(crate) fn edit_field_key(&mut self, ks: &Keystroke, cx: &mut Context<Self>) {
        let Some(mut text) = self.field_text().map(str::to_owned) else {
            return;
        };
        let (anchor, cursor) = self.edit_selection(&text);
        self.edit_anchor = anchor;
        self.edit_cursor = cursor;
        let lo = anchor.min(cursor);
        let hi = anchor.max(cursor);
        let cmd = ks.modifiers.control || ks.modifiers.platform;
        let name = ks.key.to_ascii_lowercase();
        if cmd && name == "a" {
            self.edit_anchor = 0;
            self.edit_cursor = text.len();
        } else if cmd && (name == "c" || name == "x") {
            if lo != hi {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text[lo..hi].to_string()));
                if name == "x" {
                    text.replace_range(lo..hi, "");
                    self.edit_cursor = lo;
                    self.edit_anchor = lo;
                }
            }
        } else if matches!(
            name.as_str(),
            "left" | "arrowleft" | "right" | "arrowright" | "home" | "end"
        ) {
            let next = match name.as_str() {
                "left" | "arrowleft" => {
                    if lo != hi && !ks.modifiers.shift {
                        lo
                    } else if cmd {
                        term_ui::previous_word(&text, cursor)
                    } else {
                        term_ui::previous_grapheme(&text, cursor)
                    }
                }
                "right" | "arrowright" => {
                    if lo != hi && !ks.modifiers.shift {
                        hi
                    } else if cmd {
                        term_ui::next_word(&text, cursor)
                    } else {
                        term_ui::next_grapheme(&text, cursor)
                    }
                }
                "home" => 0,
                "end" => text.len(),
                _ => cursor,
            };
            if !ks.modifiers.shift {
                self.edit_anchor = next;
            }
            self.edit_cursor = next;
        } else {
            let replacement = if cmd && name == "v" {
                cx.read_from_clipboard().and_then(|v| v.text())
            } else if !cmd && !ks.modifiers.alt {
                ks.key_char.clone()
            } else {
                None
            };
            if let Some(value) = replacement {
                let value = value.lines().next().unwrap_or("").to_string();
                text.replace_range(lo..hi, &value);
                self.edit_cursor = lo + value.len();
                self.edit_anchor = self.edit_cursor;
            } else if name == "backspace" || name == "delete" {
                let range = if lo != hi {
                    lo..hi
                } else if name == "backspace" {
                    (if cmd {
                        term_ui::previous_word(&text, cursor)
                    } else {
                        term_ui::previous_grapheme(&text, cursor)
                    })..cursor
                } else {
                    cursor..(if cmd {
                        term_ui::next_word(&text, cursor)
                    } else {
                        term_ui::next_grapheme(&text, cursor)
                    })
                };
                self.edit_cursor = range.start;
                self.edit_anchor = range.start;
                text.replace_range(range, "");
            }
        }
        if let Some(target) = self.field_text_mut() {
            *target = text;
        }
        self.ime_marked = None;
        self.caret_on = true;
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        if self.active_field != FilesField::None
            && ks.key_char.is_some()
            && !ks.modifiers.control
            && !ks.modifiers.alt
            && !ks.modifiers.platform
        {
            cx.stop_propagation();
        }
        if self.state.operation.is_some() {
            match ks.key.as_str() {
                "escape" => {
                    self.state.cancel_operation();
                    self.active_field = FilesField::None;
                    self.ime_marked = None;
                    cx.stop_propagation();
                    cx.notify();
                }
                "enter" | "return" => {
                    self.submit_filer_operation(cx);
                    cx.stop_propagation();
                }
                _ => {
                    if self.active_field == FilesField::Operation {
                        self.edit_field_key(ks, cx);
                    }
                }
            }
            return;
        }
        if self.active_field == FilesField::Path {
            if ks.key == "enter" || ks.key == "return" {
                let remote = self.filer_is_remote(&*cx);
                if self.host.source(&*cx).is_ssh || remote {
                    let path = self.state.path_draft.clone();
                    self.active_field = FilesField::None;
                    self.ime_marked = None;
                    self.request_remote_filer(path, cx);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if !self.local_filer_allowed(&*cx) {
                    self.active_field = FilesField::None;
                    self.host.set_status(
                        &mut *cx,
                        term_i18n::i18n("Switch to a local terminal to access local files.")
                            .to_string(),
                    );
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                let path = self.state.path_draft.clone();
                self.local_navigate(path);
                self.active_field = FilesField::None;
                self.ime_marked = None;
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if ks.key == "escape" {
                self.active_field = FilesField::None;
                self.ime_marked = None;
                self.host.focus_active_terminal(window, &mut *cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            self.caret_on = true;
            self.edit_field_key(ks, cx);
            return;
        }
        if self.active_field == FilesField::Search {
            if ks.key == "escape" {
                self.apply_filer_action(FilerAction::CloseSearch, cx);
                self.ime_marked = None;
                self.host.focus_active_terminal(window, &mut *cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            self.caret_on = true;
            self.edit_field_key(ks, cx);
            return;
        }
        if self.active_field == FilesField::None
            && self.local_filer_allowed(&*cx)
            && !self.host.has_open_popover(&*cx)
        {
            if ks.key == "f5" {
                self.refresh_filer(cx);
                cx.stop_propagation();
                return;
            }
            if matches!(ks.key.as_str(), "enter" | "return")
                && self.state.filer.selected_path.is_some()
            {
                self.open_filer_selection(cx);
                cx.stop_propagation();
                return;
            }
        }
        if self.active_field == FilesField::None
            && self.local_filer_allowed(&*cx)
            && self.state.filer.selected_path.is_some()
        {
            if matches!(ks.key.as_str(), "up" | "arrowup" | "down" | "arrowdown") {
                let direction = if matches!(ks.key.as_str(), "up" | "arrowup") {
                    -1
                } else {
                    1
                };
                self.state
                    .filer
                    .move_selection(direction, ks.modifiers.shift);
                if let Some(path) = &self.state.filer.selected_path {
                    if let Some(index) = self
                        .state
                        .filer
                        .visible_entries()
                        .iter()
                        .take(250)
                        .position(|entry| &entry.path == path)
                    {
                        self.scroll_v.scroll_to_item(index);
                    }
                }
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if ks.key == "f2" {
                self.begin_filer_operation(FilerOperation::Rename, window, cx);
                cx.stop_propagation();
                return;
            }
            if ks.key == "delete" {
                self.begin_filer_operation(FilerOperation::Delete, window, cx);
                cx.stop_propagation();
            }
        }
    }
}

impl EntityInputHandler for Panel {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text = self.field_text()?;
        let r = utf16_range(text, range);
        *adjusted = Some(byte_to_utf16(text, r.start)..byte_to_utf16(text, r.end));
        Some(text[r].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let text = self.field_text()?;
        let (anchor, cursor) = self.edit_selection(text);
        Some(UTF16Selection {
            range: byte_to_utf16(text, anchor.min(cursor))..byte_to_utf16(text, anchor.max(cursor)),
            reversed: cursor < anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.ime_marked_utf16()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.ime_marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_replace(range, text, false, None, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_replace(range, text, true, selection, cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let text = self.field_text()?;
        let byte = utf16_to_byte(text, range.start);
        let x = text[..byte]
            .chars()
            .map(|c| if c.is_ascii() { 7.0 } else { 12.0 })
            .sum::<f32>();
        let x = (bounds.origin.x + px(8.0 + x))
            .min(bounds.right() - px(1.0))
            .max(bounds.left());
        let y = (bounds.origin.y + px(4.0))
            .min(bounds.bottom() - px(1.0))
            .max(bounds.top());
        Some(Bounds::new(point(x, y), size(px(1.0), px(18.0))))
    }

    fn character_index_for_point(
        &mut self,
        _: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.field_text()?.encode_utf16().count())
    }
}
