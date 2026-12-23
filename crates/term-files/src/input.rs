//! Keyboard and IME editing for Files panel inputs (path, search, operation).
use crate::Panel;
use crate::state::{FilerOperation, FilesField};
use crate::view::FilerAction;
use gpui::{Context, KeyDownEvent, Window};
use std::ops::Range;
use term_ui::{ImeTextField, TextEdit};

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
            self.reset_caret();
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
            self.reset_caret();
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

impl ImeTextField for Panel {
    fn ime_text(&self) -> Option<&str> {
        self.field_text()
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
        let Some(current) = self.field_text() else {
            return;
        };
        let marked = self.ime_marked.clone();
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
        self.ime_marked = edit.marked;
        self.reset_caret();
        cx.notify();
    }
}

term_ui::impl_ime_text_input!(Panel);
