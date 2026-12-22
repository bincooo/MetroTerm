//! Keyboard and IME editing for the Explorer filter input and inline dialog name.
use crate::{ActiveField, Panel};
use gpui::{Context, Window};
use std::ops::Range;
use term_ui::{ImeTextField, TextEdit};

impl Panel {
    pub(crate) fn field_text(&self) -> Option<&str> {
        match self.active_field {
            ActiveField::Filter => Some(self.state.filter.as_str()),
            ActiveField::DialogName => Some(self.state.name_draft.as_str()),
            ActiveField::None => None,
        }
    }

    fn field_text_mut(&mut self) -> Option<&mut String> {
        match self.active_field {
            ActiveField::Filter => Some(&mut self.state.filter),
            ActiveField::DialogName => Some(&mut self.state.name_draft),
            ActiveField::None => None,
        }
    }

    #[must_use]
    pub fn edit_selection(&self, text: &str) -> (usize, usize) {
        term_ui::clamp_selection(text, self.edit_anchor, self.edit_cursor)
    }

    pub(crate) fn edit_field_key(&mut self, ks: &gpui::Keystroke, cx: &mut Context<Self>) {
        let Some(mut text) = self.field_text().map(str::to_owned) else {
            return;
        };
        TextEdit::new(&mut text, &mut self.edit_anchor, &mut self.edit_cursor)
            .apply_single_line_key(ks, cx);
        if let Some(target) = self.field_text_mut() {
            *target = text;
        }
        self.ime_marked = None;
        self.reset_caret();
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
        if self.state.dialog.is_some() {
            match ks.key.as_str() {
                "escape" => {
                    self.cancel_dialog(window, cx);
                    cx.stop_propagation();
                }
                "enter" | "return" => {
                    self.submit_dialog(window, cx);
                    cx.stop_propagation();
                }
                _ => {
                    if self.active_field == ActiveField::DialogName {
                        self.edit_field_key(ks, cx);
                    }
                }
            }
            return;
        }
        if self.active_field == ActiveField::Filter {
            if ks.key == "escape" {
                self.active_field = ActiveField::None;
                self.ime_marked = None;
                self.host.focus_terminal(window, &mut *cx);
                cx.notify();
                return;
            }
            self.reset_caret();
            self.edit_field_key(ks, cx);
        }
    }
}

impl ImeTextField for Panel {
    fn ime_text(&self) -> Option<&str> {
        self.field_text()
    }

    fn ime_selection(&self, text: &str) -> (usize, usize) {
        self.edit_selection(text)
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
        let Some(current) = self.field_text() else {
            return;
        };
        let marked = (self.ime_field == self.active_field)
            .then(|| self.ime_marked.clone())
            .flatten();
        let replace =
            term_ui::ime_replacement_range(current, range, marked, self.edit_selection(current));
        let line = replacement.lines().next().unwrap_or("");
        let Some(text) = self.field_text_mut() else {
            return;
        };
        let Some(edit) = term_ui::commit_ime_edit(text, replace, line, mark, new_selection) else {
            return;
        };
        self.edit_anchor = edit.anchor;
        self.edit_cursor = edit.cursor;
        self.ime_field = self.active_field;
        self.ime_marked = edit.marked;
        self.reset_caret();
        cx.notify();
    }
}

term_ui::impl_ime_text_input!(Panel);
