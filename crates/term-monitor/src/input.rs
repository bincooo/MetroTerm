//! Keyboard and IME editing for the Monitor process search field.
use crate::Panel;
use gpui::{Context, Window};
use std::ops::Range;
use term_ui::{ImeTextField, TextEdit};

impl Panel {
    #[must_use]
    pub fn edit_selection(&self, text: &str) -> (usize, usize) {
        term_ui::clamp_selection(text, self.edit_anchor, self.edit_cursor)
    }

    pub(crate) fn edit_field_key(&mut self, ks: &gpui::Keystroke, cx: &mut Context<Self>) {
        TextEdit::new(
            &mut self.state.query,
            &mut self.edit_anchor,
            &mut self.edit_cursor,
        )
        .apply_single_line_key(ks, cx);
        self.ime_marked = None;
        self.reset_caret();
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn on_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        if !self.search_focused {
            return;
        }
        if self.search_focused
            && ks.key_char.is_some()
            && !ks.modifiers.control
            && !ks.modifiers.alt
            && !ks.modifiers.platform
        {
            cx.stop_propagation();
        }
        if ks.key == "escape" {
            self.search_focused = false;
            self.state.search_open = false;
            self.state.query.clear();
            self.ime_marked = None;
            cx.notify();
            return;
        }
        self.reset_caret();
        self.edit_field_key(ks, cx);
    }
}

impl ImeTextField for Panel {
    fn ime_text(&self) -> Option<&str> {
        Some(&self.state.query)
    }

    fn ime_selection(&self, text: &str) -> (usize, usize) {
        self.edit_selection(text)
    }

    fn ime_marked_range(&self) -> Option<Range<usize>> {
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
        let replace = term_ui::ime_replacement_range(
            &self.state.query,
            range,
            self.ime_marked.clone(),
            self.edit_selection(&self.state.query),
        );
        let line = replacement.lines().next().unwrap_or("");
        let Some(edit) =
            term_ui::commit_ime_edit(&mut self.state.query, replace, line, mark, new_selection)
        else {
            return;
        };
        self.edit_anchor = edit.anchor;
        self.edit_cursor = edit.cursor;
        self.ime_marked = edit.marked;
        self.reset_caret();
        cx.notify();
    }
}

term_ui::impl_ime_text_input!(Panel);
