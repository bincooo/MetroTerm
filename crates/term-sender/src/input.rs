//! Keyboard and IME editing for the Sender panel's editor and number fields.
use crate::{ActiveField, NumberDraft, NumberField, Panel};
use gpui::{Bounds, Context, Pixels, Window, point, px};
use std::ops::Range;
use term_i18n::i18n;
use term_ui::{ImeTextField, TextEdit};

impl Panel {
    pub(crate) fn editor_selection(&self, text: &str) -> (usize, usize) {
        if self.active_field != ActiveField::Editor {
            return (text.len(), text.len());
        }
        term_ui::clamp_selection(text, self.edit_anchor, self.state.cursor)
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
        let mut edit = TextEdit::new(&mut text, &mut self.edit_anchor, &mut self.state.cursor);
        let cmd = ks.modifiers.control || ks.modifiers.platform;
        let shift = ks.modifiers.shift;
        match ks.key.to_ascii_lowercase().as_str() {
            "a" if cmd => edit.select_all(),
            name @ ("c" | "x") if cmd => edit.copy(name == "x", cx),
            "left" | "arrowleft" => edit.move_left(shift, cmd),
            "right" | "arrowright" => edit.move_right(shift, cmd),
            "home" => edit.move_to(term_ui::line_start(edit.text, *edit.cursor), shift),
            "end" => edit.move_to(term_ui::line_end(edit.text, *edit.cursor), shift),
            "up" | "arrowup" => edit.move_to(line_above(edit.text, *edit.cursor), shift),
            "down" | "arrowdown" => edit.move_to(line_below(edit.text, *edit.cursor), shift),
            name => {
                let plain = !cmd && !ks.modifiers.alt;
                let replacement = if cmd && name == "v" {
                    cx.read_from_clipboard().and_then(|v| v.text())
                } else if plain && name == "enter" {
                    Some("\n".to_string())
                } else if plain && name == "tab" {
                    Some("  ".to_string())
                } else if plain {
                    ks.key_char.clone()
                } else {
                    None
                };
                if let Some(value) = replacement {
                    edit.insert(&normalize_newlines(&value));
                } else if name == "backspace" || name == "delete" {
                    edit.delete(name == "delete", cmd);
                }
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

impl ImeTextField for Panel {
    fn ime_text(&self) -> Option<&str> {
        (self.active_field == ActiveField::Editor).then_some(self.state.buffer.as_str())
    }

    fn ime_selection(&self, text: &str) -> (usize, usize) {
        self.editor_selection(text)
    }

    fn ime_marked_range(&self) -> Option<Range<usize>> {
        if self.ime_field != self.active_field {
            return None;
        }
        self.ime_marked.clone()
    }

    fn ime_unmark(&mut self) {
        self.ime_marked = None;
    }

    fn ime_replace(
        &mut self,
        range: Option<Range<usize>>,
        replacement: &str,
        mark: bool,
        new_selection: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = self.ime_text() else {
            return;
        };
        let marked = (self.ime_field == self.active_field)
            .then(|| self.ime_marked.clone())
            .flatten();
        let replace =
            term_ui::ime_replacement_range(current, range, marked, self.editor_selection(current));
        let clean = normalize_newlines(replacement);
        let Some(edit) =
            term_ui::commit_ime_edit(&mut self.state.buffer, replace, &clean, mark, new_selection)
        else {
            return;
        };
        self.edit_anchor = edit.anchor;
        self.state.cursor = edit.cursor;
        self.ime_field = ActiveField::Editor;
        self.ime_marked = edit.marked;
        self.caret_on = true;
        cx.notify();
    }

    fn ime_caret_bounds(&self, before: &str, element: Bounds<Pixels>) -> Bounds<Pixels> {
        let line = before.rsplit('\n').next().unwrap_or("");
        let row = before.bytes().filter(|b| *b == b'\n').count() as f32;
        let scroll = self.scroll_handle.offset();
        term_ui::clamped_caret_bounds(
            element,
            point(
                px(44.0 + term_ui::estimated_text_width(line)) + scroll.x,
                px(4.0 + row * 20.0) + scroll.y,
            ),
            px(20.0),
        )
    }
}

term_ui::impl_ime_text_input!(Panel);

fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Caret position one line up at the same character column, or `cursor` on the first line.
fn line_above(text: &str, cursor: usize) -> usize {
    let start = term_ui::line_start(text, cursor);
    if start == 0 {
        return cursor;
    }
    let column = text[start..cursor].chars().count();
    column_offset(
        text,
        term_ui::line_start(text, start - 1),
        start - 1,
        column,
    )
}

/// Caret position one line down at the same character column, or `cursor` on the last line.
fn line_below(text: &str, cursor: usize) -> usize {
    let end = term_ui::line_end(text, cursor);
    if end == text.len() {
        return cursor;
    }
    let column = text[term_ui::line_start(text, cursor)..cursor]
        .chars()
        .count();
    column_offset(text, end + 1, term_ui::line_end(text, end + 1), column)
}

/// Byte offset of character `column` within `start..end`, or `end` when the line is shorter.
fn column_offset(text: &str, start: usize, end: usize, column: usize) -> usize {
    start
        + text[start..end]
            .char_indices()
            .nth(column)
            .map_or(end - start, |(i, _)| i)
}
