//! Keyboard and IME editing for the Sender panel's editor and number fields.
use crate::{ActiveField, NumberDraft, NumberField, Panel};
use gpui::{Bounds, Context, EntityInputHandler, Pixels, UTF16Selection, Window, point, px, size};
use std::ops::Range;
use term_i18n::i18n;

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
    pub(crate) fn editor_selection(&self, text: &str) -> (usize, usize) {
        if self.active_field != ActiveField::Editor {
            return (text.len(), text.len());
        }
        let clamp = |n: usize| {
            let mut n = n.min(text.len());
            while !text.is_char_boundary(n) {
                n -= 1;
            }
            n
        };
        (clamp(self.edit_anchor), clamp(self.state.cursor))
    }

    fn ime_text(&self) -> Option<&str> {
        (self.active_field == ActiveField::Editor).then_some(self.state.buffer.as_str())
    }

    fn ime_text_mut(&mut self) -> Option<&mut String> {
        (self.active_field == ActiveField::Editor).then_some(&mut self.state.buffer)
    }

    fn ime_marked_utf16(&self) -> Option<Range<usize>> {
        if self.ime_field != self.active_field {
            return None;
        }
        let text = self.ime_text()?;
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
        let Some(current) = self.ime_text().map(str::to_owned) else {
            return;
        };
        let (anchor, cursor) = self.editor_selection(&current);
        let replace = range
            .map(|r| utf16_range(&current, r))
            .or_else(|| {
                (self.ime_field == self.active_field)
                    .then(|| self.ime_marked.clone())
                    .flatten()
            })
            .unwrap_or(anchor.min(cursor)..anchor.max(cursor));
        let clean = replacement.replace("\r\n", "\n").replace('\r', "\n");
        let start = replace.start;
        let Some(text) = self.ime_text_mut() else {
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
        self.state.cursor = new_cursor;
        self.ime_field = ActiveField::Editor;
        self.ime_marked = if marked && !clean.is_empty() {
            Some(start..start + clean.len())
        } else {
            None
        };
        self.caret_on = true;
        cx.notify();
    }

    pub(crate) fn handle_number_key(
        &mut self,
        field: NumberField,
        key: &gpui::Keystroke,
        pasted: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.start_number_edit(field, cx);
        let name = key.key.to_ascii_lowercase();
        if name == "enter" || name == "return" {
            self.commit_number_edit(cx);
            self.active_field = ActiveField::None;
            cx.notify();
            return;
        }
        if matches!(name.as_str(), "up" | "arrowup" | "down" | "arrowdown") {
            self.commit_number_edit(cx);
            let mult = if key.modifiers.shift { 10 } else { 1 };
            let delta = if matches!(name.as_str(), "up" | "arrowup") {
                mult
            } else {
                -mult
            };
            match field {
                NumberField::Count => self.state.step_repeat(delta),
                NumberField::Interval => self.state.step_interval(delta),
            }
            let text = self.number_value_text(field);
            self.number_draft = Some(NumberDraft::new(field, text));
            self.active_field = ActiveField::Number(field);
        } else {
            let decimal = field == NumberField::Interval
                && self.state.granularity == crate::SendGranularity::Line;
            if let Some(draft) = self.number_draft.as_mut() {
                let command = key.modifiers.control || key.modifiers.platform;
                if command && name == "a" {
                    draft.edit("select-all", None, decimal);
                } else if command && matches!(name.as_str(), "c" | "x") {
                    let range = draft.selection();
                    if !range.is_empty() {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                            draft.text[range.clone()].to_string(),
                        ));
                        if name == "x" {
                            draft.edit("delete", None, decimal);
                        }
                    }
                } else if let Some(text) = pasted.as_deref() {
                    draft.edit("insert", Some(text), decimal);
                } else if matches!(
                    name.as_str(),
                    "left"
                        | "arrowleft"
                        | "right"
                        | "arrowright"
                        | "home"
                        | "end"
                        | "backspace"
                        | "delete"
                ) {
                    if matches!(
                        name.as_str(),
                        "left" | "arrowleft" | "right" | "arrowright" | "home" | "end"
                    ) {
                        draft.move_cursor(&name, key.modifiers.shift);
                    } else {
                        draft.edit(&name, None, decimal);
                    }
                } else if !command && !key.modifiers.alt {
                    draft.edit("insert", key.key_char.as_deref(), decimal);
                }
            }
        }
        self.caret_on = true;
        cx.notify();
    }

    pub(crate) fn handle_editor_key(&mut self, ks: &gpui::Keystroke, cx: &mut Context<Self>) {
        let mut text = self.state.buffer.clone();
        let (anchor, cursor) = self.editor_selection(&text);
        self.edit_anchor = anchor;
        self.state.cursor = cursor;
        let lo = anchor.min(cursor);
        let hi = anchor.max(cursor);
        let cmd = ks.modifiers.control || ks.modifiers.platform;
        let name = ks.key.to_ascii_lowercase();
        if cmd && name == "a" {
            self.edit_anchor = 0;
            self.state.cursor = text.len();
        } else if cmd && (name == "c" || name == "x") {
            if lo != hi {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text[lo..hi].to_string()));
                if name == "x" {
                    text.replace_range(lo..hi, "");
                    self.state.cursor = lo;
                    self.edit_anchor = lo;
                }
            }
        } else if matches!(
            name.as_str(),
            "left"
                | "arrowleft"
                | "right"
                | "arrowright"
                | "home"
                | "end"
                | "up"
                | "arrowup"
                | "down"
                | "arrowdown"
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
                "home" => text[..cursor].rfind('\n').map_or(0, |i| i + 1),
                "end" => text[cursor..].find('\n').map_or(text.len(), |i| cursor + i),
                _ => {
                    let start = text[..cursor].rfind('\n').map_or(0, |i| i + 1);
                    let col = text[start..cursor].chars().count();
                    let target = if name == "up" || name == "arrowup" {
                        (start > 0).then(|| {
                            let end = start - 1;
                            let first = text[..end].rfind('\n').map_or(0, |i| i + 1);
                            (first, end)
                        })
                    } else {
                        text[cursor..].find('\n').map(|i| {
                            let first = cursor + i + 1;
                            let end = text[first..].find('\n').map_or(text.len(), |j| first + j);
                            (first, end)
                        })
                    };
                    target.map_or(cursor, |(first, end)| {
                        first
                            + text[first..end]
                                .char_indices()
                                .nth(col)
                                .map_or(end - first, |(i, _)| i)
                    })
                }
            };
            if !ks.modifiers.shift {
                self.edit_anchor = next;
            }
            self.state.cursor = next;
        } else {
            let replacement = if cmd && name == "v" {
                cx.read_from_clipboard().and_then(|v| v.text())
            } else if !cmd && !ks.modifiers.alt && name == "enter" {
                Some("\n".to_string())
            } else if !cmd && !ks.modifiers.alt && name == "tab" {
                Some("  ".to_string())
            } else if !cmd && !ks.modifiers.alt {
                ks.key_char.clone()
            } else {
                None
            };
            if let Some(value) = replacement {
                let value = value.replace("\r\n", "\n").replace('\r', "\n");
                text.replace_range(lo..hi, &value);
                self.state.cursor = lo + value.len();
                self.edit_anchor = self.state.cursor;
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
                self.state.cursor = range.start;
                self.edit_anchor = range.start;
                text.replace_range(range, "");
            }
        }
        self.state.buffer = text;
        self.state.cursor = self.state.cursor.min(self.state.buffer.len());
        self.edit_anchor = self.edit_anchor.min(self.state.buffer.len());
        self.ime_marked = None;
        self.caret_on = true;
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn on_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        if self.active_field != ActiveField::None
            && ks.key_char.is_some()
            && !ks.modifiers.control
            && !ks.modifiers.alt
            && !ks.modifiers.platform
        {
            cx.stop_propagation();
        }
        if ks.key == "escape" {
            if self.active_field == ActiveField::Editor && self.state.is_running {
                self.state.stop_run();
                self.state.run_id = None;
                self.host.set_status(
                    cx,
                    i18n("Sender stopped; remaining input was cancelled.").to_string(),
                );
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.active_field != ActiveField::None {
                self.commit_number_edit(cx);
                self.active_field = ActiveField::None;
                self.ime_marked = None;
                self.host.close_popovers(cx);
                self.host.focus_terminal(window, cx);
                cx.notify();
            }
            return;
        }
        if self.active_field == ActiveField::None {
            return;
        }
        self.caret_on = true;
        let clip_paste = if (ks.modifiers.control || ks.modifiers.platform)
            && ks.key.eq_ignore_ascii_case("v")
        {
            cx.read_from_clipboard().and_then(|it| it.text())
        } else {
            None
        };
        match self.active_field {
            ActiveField::Editor => {
                if ks.modifiers.control && ks.key == "enter" {
                    self.dispatch(cx);
                    return;
                }
                self.handle_editor_key(ks, cx);
            }
            ActiveField::Number(field) => {
                self.handle_number_key(field, ks, clip_paste, cx);
                cx.stop_propagation();
            }
            ActiveField::None => {}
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
        let text = self.ime_text()?;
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
        let text = self.ime_text()?;
        let (anchor, cursor) = self.editor_selection(text);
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
        let text = self.ime_text()?;
        let byte = utf16_to_byte(text, range.start);
        let prefix = &text[..byte];
        let line = prefix.rsplit('\n').next().unwrap_or("");
        let x = line
            .chars()
            .map(|c| if c.is_ascii() { 7.0 } else { 12.0 })
            .sum::<f32>();
        let row = prefix.bytes().filter(|b| *b == b'\n').count() as f32;
        let sx = self.scroll_handle.offset().x;
        let sy = self.scroll_handle.offset().y;
        let x = (bounds.origin.x + px(44.0 + x) + sx)
            .min(bounds.right() - px(1.0))
            .max(bounds.left());
        let y = (bounds.origin.y + px(4.0 + row * 20.0) + sy)
            .min(bounds.bottom() - px(1.0))
            .max(bounds.top());
        Some(Bounds::new(point(x, y), size(px(1.0), px(20.0))))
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
        Some(self.ime_text()?.encode_utf16().count())
    }
}
