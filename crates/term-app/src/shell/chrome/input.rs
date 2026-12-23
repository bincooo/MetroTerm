use super::*;
use term_ui::TextEdit;

/// Limits of a numeric settings field.
struct NumberRange {
    min: f64,
    max: f64,
    /// Arrow key increment, ten times larger with Shift.
    step: f64,
    /// Typed fractions are rounded rather than truncated.
    round: bool,
}

fn number_range(field: &str) -> Option<NumberRange> {
    let (min, max, step, round) = match field {
        "ns-port" | "ns-default-ssh-port" | "ns-proxy-port" | "pref-mcp-port" => {
            (1.0, 65535.0, 1.0, false)
        }
        "ns-baud" => (1.0, 4_000_000.0, 1200.0, false),
        "set-font-size" | "pref-font-size" => (10.0, 24.0, 1.0, true),
        "pref-ui-font-size" => (10.0, 16.0, 1.0, true),
        "pref-scrollback" => (1_000.0, 200_000.0, 1000.0, false),
        "pref-lock-idle" => (0.0, 1440.0, 1.0, false),
        "log-size" => (0.0, 1024.0, 1.0, false),
        "log-keep" => (0.0, 20.0, 1.0, false),
        _ => return None,
    };
    Some(NumberRange {
        min,
        max,
        step,
        round,
    })
}

impl Workbench {
    /// An activity event (focus, click, typing, IME, programmatic rewrite):
    /// show the caret and restart the blink phase.
    pub(in crate::shell) fn reset_caret(&mut self) {
        self.input_caret.reset();
    }

    /// Drop stale input focus after the surface loses focus. Text and
    /// selection data stay intact so refocusing restores them; a pending
    /// number draft is applied without being discarded.
    pub(in crate::shell) fn clear_stale_input(&mut self, cx: &mut Context<Self>) -> bool {
        if self.active_input == ActiveTextInput::None {
            return false;
        }
        if let Some(draft) = self.number_draft.clone() {
            self.apply_number_draft(&draft, cx);
        }
        self.active_input = ActiveTextInput::None;
        true
    }

    /// Clear stale Workbench input focus unless another modal or native
    /// confirmation owns the keyboard. Shared by blur, window-activation and
    /// render fallbacks so their guards cannot drift apart.
    pub(in crate::shell) fn clear_stale_input_when_unowned(
        &mut self,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.layout.active_modal.is_some() || self.dialog_state.native_confirmation_open {
            return false;
        }
        self.clear_stale_input(cx)
    }

    /// Whether `field` owns keyboard focus in the window described by `focus`.
    pub(in crate::shell) fn field_focused(
        &self,
        focus: CaretFocus,
        field: ActiveTextInput,
    ) -> bool {
        self.active_input == field && focus.focused
    }

    /// Whether the caret for `field` should be painted: focused field, active
    /// window, collapsed selection and a visible blink phase.
    pub(in crate::shell) fn caret_paintable(
        &self,
        focus: CaretFocus,
        field: ActiveTextInput,
        selection: Option<(usize, usize)>,
    ) -> bool {
        focus.caret_paintable(
            self.active_input == field,
            selection,
            self.input_caret.visible(),
        )
    }

    pub(in crate::shell) fn number_value_text(&self, field: &str) -> String {
        self.number_value(field)
            .map_or_else(String::new, |value| format!("{value:.0}"))
    }

    fn number_value(&self, field: &str) -> Option<f64> {
        Some(match field {
            "ns-port" => self.draft_state.draft_session_port.into(),
            "ns-default-ssh-port" => self.draft_state.draft_default_ssh_port.into(),
            "ns-baud" => self.draft_state.draft_serial.baud_rate.into(),
            "ns-proxy-port" => self.proxy_state.draft_proxy_port.into(),
            "set-font-size" => self.layout.font_size_px.into(),
            "pref-font-size" => self.preferences_draft.font_size_px.into(),
            "pref-ui-font-size" => self.preferences_draft.ui_font_size.into(),
            "pref-scrollback" => self.preferences_draft.scrollback_lines.into(),
            "pref-mcp-port" => self.preferences_draft.mcp.port.into(),
            "pref-lock-idle" => self.preferences_draft.lock_idle_minutes.into(),
            "log-size" => self.log_draft.max_size_mb.into(),
            "log-keep" => self.log_draft.keep.into(),
            _ => return None,
        })
    }

    /// Stores a value already limited to the field's [`number_range`].
    fn set_number_value(&mut self, field: &str, value: f64, cx: &mut Context<Self>) {
        match field {
            "ns-port" => self.draft_state.draft_session_port = value as u16,
            "ns-default-ssh-port" => self.draft_state.draft_default_ssh_port = value as u16,
            "ns-baud" => self.draft_state.draft_serial.baud_rate = value as u32,
            "ns-proxy-port" => self.proxy_state.draft_proxy_port = value as u16,
            "set-font-size" => {
                self.update_terminal_font_size(value as f32 - self.layout.font_size_px, cx)
            }
            "pref-font-size" => self.preferences_draft.font_size_px = value as f32,
            "pref-ui-font-size" => self.preferences_draft.ui_font_size = value as u32,
            "pref-scrollback" => self.preferences_draft.scrollback_lines = value as u32,
            "pref-mcp-port" => self.preferences_draft.mcp.port = value as u16,
            "pref-lock-idle" => self.preferences_draft.lock_idle_minutes = value as u32,
            "log-size" => self.log_draft.max_size_mb = value as u32,
            "log-keep" => self.log_draft.keep = value as u32,
            _ => {}
        }
    }

    pub(in crate::shell) fn start_number_edit(
        &mut self,
        field: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self
            .number_draft
            .as_ref()
            .is_none_or(|draft| draft.field != field)
        {
            self.commit_number_edit(cx);
            self.number_draft = Some(NumberDraft::new(field, self.number_value_text(field)));
        }
        self.active_input = ActiveTextInput::NumberField(field);
        self.reset_caret();
    }

    pub(in crate::shell) fn commit_number_edit(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.number_draft.take() else {
            return;
        };
        self.apply_number_draft(&draft, cx);
    }

    /// Apply a number draft's text to the bound setting without consuming the
    /// draft, so blur can commit while preserving the draft text and selection.
    fn apply_number_draft(&mut self, draft: &NumberDraft, cx: &mut Context<Self>) {
        if let Ok(value) = draft.text.parse::<f64>()
            && value.is_finite()
            && value >= 0.0
            && let Some(range) = number_range(draft.field)
        {
            let value = if range.round {
                value.round()
            } else {
                value.floor()
            };
            self.set_number_value(draft.field, value.clamp(range.min, range.max), cx);
        }
    }

    pub(in crate::shell) fn number_display_parts(
        &self,
        field: &str,
        value: String,
        focused: bool,
    ) -> (String, String, Option<(usize, usize)>) {
        if focused {
            if let Some(draft) = self.number_draft.as_ref().filter(|d| d.field == field) {
                let cursor = draft.cursor.min(draft.text.len());
                return (
                    draft.text[..cursor].to_owned(),
                    draft.text[cursor..].to_owned(),
                    (!draft.selection().is_empty())
                        .then(|| (draft.selection().start, draft.selection().end)),
                );
            }
        }
        (value, String::new(), None)
    }

    pub(in crate::shell) fn handle_number_key(
        &mut self,
        field: &'static str,
        key: &gpui::Keystroke,
        pasted: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.start_number_edit(field, cx);
        let name = key.key.to_ascii_lowercase();
        if name == "enter" || name == "return" {
            self.commit_number_edit(cx);
            self.active_input = ActiveTextInput::None;
            cx.notify();
            return;
        }
        if matches!(name.as_str(), "up" | "arrowup" | "down" | "arrowdown") {
            self.commit_number_edit(cx);
            let mult = if key.modifiers.shift { 10 } else { 1 };
            let delta = if name == "up" || name == "arrowup" {
                mult
            } else {
                -mult
            };
            // The live terminal size steps by delta, keeping any fraction from the config.
            if field == "set-font-size" {
                self.update_terminal_font_size(delta as f32, cx);
            } else if let (Some(range), Some(value)) =
                (number_range(field), self.number_value(field))
            {
                let value = (value + f64::from(delta) * range.step).clamp(range.min, range.max);
                self.set_number_value(field, value, cx);
            }
            self.number_draft = Some(NumberDraft::new(field, self.number_value_text(field)));
        } else {
            let decimal = false;
            if let Some(draft) = self.number_draft.as_mut() {
                let command = key.modifiers.control || key.modifiers.platform;
                if command && name == "a" {
                    draft.edit("select-all", None, decimal);
                } else if command && matches!(name.as_str(), "c" | "x") {
                    let range = draft.selection();
                    if !range.is_empty() {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                            draft.text[range].to_owned(),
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
        cx.notify();
    }

    pub(in crate::shell) fn init_edit_selection(&mut self, cx: &App) {
        let field = self.active_input;
        if self.edit_field != field {
            let n = self.ime_text(cx).map_or(0, |text| text.len());
            self.edit_field = field;
            self.edit_cursor = n;
            self.edit_anchor = self.edit_cursor;
        }
    }

    pub(in crate::shell) fn edit_selection(
        &self,
        field: ActiveTextInput,
        text: &str,
    ) -> (usize, usize) {
        if self.edit_field != field {
            return (text.len(), text.len());
        }
        let clamp = |n: usize| {
            let mut n = n.min(text.len());
            while !text.is_char_boundary(n) {
                n -= 1;
            }
            n
        };
        (clamp(self.edit_anchor), clamp(self.edit_cursor))
    }

    pub(in crate::shell) fn edit_value_view(
        &self,
        focus: CaretFocus,
        field: ActiveTextInput,
        text: &str,
        display: &str,
    ) -> gpui::Div {
        let ui = &self.theme.ui;
        let field_focused = self.field_focused(focus, field);
        let (anchor, cursor) = self.edit_selection(field, text);
        let lo = anchor.min(cursor);
        let hi = anchor.max(cursor);
        let selection = (lo != hi).then_some((lo, hi));
        term_ui::render_editable_text(
            text,
            display,
            field_focused && focus.window_active,
            cursor,
            term_ui::visible_selection(field_focused, focus.window_active, selection),
            self.caret_paintable(focus, field, selection),
            term_ui::EditableTextColors {
                text: to_hsla(ui.ink),
                caret: to_hsla(ui.caret),
                selection: to_hsla(ui.control_focus),
                placeholder: to_hsla(ui.placeholder),
            },
        )
    }

    pub(in crate::shell) fn interactive_edit_value(
        &self,
        field: ActiveTextInput,
        text: String,
        start: usize,
        content: gpui::Div,
        entity: Entity<Self>,
        focus: FocusHandle,
    ) -> gpui::Stateful<gpui::Div> {
        let drag_entity = entity.clone();
        let up_entity = entity.clone();
        let is_number = matches!(field, ActiveTextInput::NumberField(_));
        let id = SharedString::from(format!("input-selection-{field:?}-{start}"));
        let viewport = self
            .text_viewports
            .borrow_mut()
            .entry(field)
            .or_default()
            .clone();
        let cursor = if self.active_input != field {
            None
        } else if is_number {
            self.number_draft.as_ref().map(|draft| draft.cursor)
        } else {
            Some(
                self.edit_selection(field, &text)
                    .1
                    .saturating_sub(start)
                    .min(text.len()),
            )
        };
        term_ui::create_scrolling_text_hitbox(
            id,
            text,
            content,
            is_number,
            viewport,
            cursor,
            move |pos, ev, window, cx| {
                window.focus(&focus, cx);
                entity.update(cx, |this, cx| {
                    let previous = this.edit_field == field;
                    if let ActiveTextInput::NumberField(id) = field {
                        this.start_number_edit(id, cx);
                        if let Some(draft) = this.number_draft.as_mut() {
                            let cursor = pos.min(draft.text.len());
                            if !ev.modifiers.shift || !previous {
                                draft.anchor = cursor;
                            }
                            draft.cursor = cursor;
                            if ev.click_count >= 2 {
                                draft.anchor = 0;
                                draft.cursor = draft.text.len();
                            }
                        }
                    } else {
                        this.commit_number_edit(cx);
                        this.active_input = field;
                        let cursor = start + pos;
                        if !ev.modifiers.shift || !previous {
                            this.edit_anchor = cursor;
                        }
                        this.edit_cursor = cursor;
                        if ev.click_count >= 2 {
                            this.edit_anchor = 0;
                            this.edit_cursor = this.ime_text(&*cx).map_or(0, |text| text.len());
                        }
                    }
                    this.edit_field = field;
                    this.ime_marked = None;
                    this.edit_dragging = ev.click_count < 2;
                    this.reset_caret();
                    cx.notify();
                });
            },
            move |pos, cx| {
                drag_entity.update(cx, |this, cx| {
                    if this.edit_dragging && this.edit_field == field {
                        if let ActiveTextInput::NumberField(_) = field {
                            if let Some(draft) = this.number_draft.as_mut() {
                                draft.cursor = pos.min(draft.text.len());
                            }
                        } else {
                            this.edit_cursor = start + pos;
                        }
                        this.reset_caret();
                        cx.notify();
                    }
                });
            },
            move |cx| {
                up_entity.update(cx, |this, _| this.edit_dragging = false);
            },
        )
    }

    /// Password hit testing uses only bullet positions and byte offsets, never the secret itself.
    pub(in crate::shell) fn interactive_masked_value(
        &self,
        field: ActiveTextInput,
        value: &str,
        content: gpui::Div,
        entity: Entity<Self>,
        focus: FocusHandle,
    ) -> gpui::Stateful<gpui::Div> {
        let mut offsets: Vec<usize> = value.char_indices().map(|(i, _)| i).collect();
        offsets.push(value.len());
        let offsets = Rc::new(offsets);
        let drag_offsets = offsets.clone();
        let drag_entity = entity.clone();
        let up_entity = entity.clone();
        let viewport = self
            .text_viewports
            .borrow_mut()
            .entry(field)
            .or_default()
            .clone();
        let cursor = (self.active_input == field).then(|| {
            let (_, cursor) = self.edit_selection(field, value);
            masked_offset(value, cursor)
        });
        term_ui::create_scrolling_text_hitbox(
            SharedString::from(format!("masked-input-{field:?}")),
            masked_text(value),
            content,
            false,
            viewport,
            cursor,
            move |pos, ev, window, cx| {
                window.focus(&focus, cx);
                let byte = offsets[(pos / PASSWORD_MASK.len_utf8()).min(offsets.len() - 1)];
                entity.update(cx, |this, cx| {
                    let previous = this.edit_field == field;
                    this.commit_number_edit(cx);
                    this.active_input = field;
                    if !ev.modifiers.shift || !previous {
                        this.edit_anchor = byte;
                    }
                    this.edit_cursor = byte;
                    if ev.click_count >= 2 {
                        this.edit_anchor = 0;
                        this.edit_cursor = this.ime_text(&*cx).map_or(0, |text| text.len());
                    }
                    this.edit_field = field;
                    this.ime_marked = None;
                    this.edit_dragging = ev.click_count < 2;
                    this.reset_caret();
                    cx.notify();
                });
            },
            move |pos, cx| {
                let byte =
                    drag_offsets[(pos / PASSWORD_MASK.len_utf8()).min(drag_offsets.len() - 1)];
                drag_entity.update(cx, |this, cx| {
                    if this.edit_dragging && this.edit_field == field {
                        this.edit_cursor = byte;
                        this.reset_caret();
                        cx.notify();
                    }
                });
            },
            move |cx| {
                up_entity.update(cx, |this, _| this.edit_dragging = false);
            },
        )
    }

    /// Handles selection and editing in the native single- and multi-line fields.
    pub(in crate::shell) fn edit_field_key(
        &mut self,
        ks: &gpui::Keystroke,
        cx: &mut Context<Self>,
    ) {
        self.init_edit_selection(&*cx);
        let Some(text) = self.ime_text(&*cx) else {
            return;
        };
        let mut text = Zeroizing::new(text);
        let (anchor, cursor) = self.edit_selection(self.active_input, &text);
        self.edit_anchor = anchor;
        self.edit_cursor = cursor;
        let field = self.active_input;
        let mut edit = TextEdit::new(&mut text, &mut self.edit_anchor, &mut self.edit_cursor);
        let cmd = ks.modifiers.control || ks.modifiers.platform;
        let shift = ks.modifiers.shift;
        match ks.key.to_ascii_lowercase().as_str() {
            "a" if cmd => edit.select_all(),
            name @ ("c" | "x") if cmd => {
                if !field.is_password() {
                    edit.copy(name == "x", cx);
                }
            }
            "left" | "arrowleft" => edit.move_left(shift, cmd),
            "right" | "arrowright" => edit.move_right(shift, cmd),
            "home" => edit.move_to(term_ui::line_start(edit.text, *edit.cursor), shift),
            "end" => edit.move_to(term_ui::line_end(edit.text, *edit.cursor), shift),
            // Fields are edited as one line: vertical arrows only collapse the selection.
            "up" | "arrowup" | "down" | "arrowdown" => edit.move_to(*edit.cursor, shift),
            name => {
                let replacement = if cmd && name == "v" {
                    cx.read_from_clipboard().and_then(|v| v.text())
                } else if !cmd && !ks.modifiers.alt {
                    ks.key_char.clone()
                } else {
                    None
                };
                if let Some(value) = replacement {
                    let value = value.lines().next().unwrap_or("").to_owned();
                    if !field.accepts_edit(edit.text.len(), edit.selection().len(), &value) {
                        cx.stop_propagation();
                        return;
                    }
                    edit.insert(&value);
                } else if name == "backspace" || name == "delete" {
                    edit.delete(name == "delete", cmd);
                }
            }
        }
        self.ime_set_text(cx, std::mem::take(&mut *text));
        self.ime_marked = None;
        self.reset_caret();
        cx.stop_propagation();
        cx.notify();
    }

    pub(in crate::shell) fn handle_text_input_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        // Printable keys are already handled here; prevent the platform's
        // text-input fallback from inserting the same character a second time.
        if self.active_input != ActiveTextInput::None
            && ks.key_char.is_some()
            && !ks.modifiers.control
            && !ks.modifiers.alt
            && !ks.modifiers.platform
        {
            cx.stop_propagation();
        }
        if matches!(self.dialog_state.window_dialog, Some(WindowDialog::Exit)) {
            if ks.key == "escape" {
                self.cancel_window_dialog(window, cx);
            } else if ks.key == "enter" || ks.key == "return" {
                self.submit_window_dialog(window, cx);
            }
            cx.stop_propagation();
            return;
        }
        if self.ssh_prompt.is_some() {
            if ks.key == "escape" {
                self.respond_ssh_prompt(false, window, cx);
            }
            cx.stop_propagation();
            return;
        }
        if self.dialog_state.window_dialog.is_some() {
            if ks.key == "escape" {
                self.cancel_window_dialog(window, cx);
                cx.stop_propagation();
            } else if ks.key == "enter" || ks.key == "return" {
                self.submit_window_dialog(window, cx);
                cx.stop_propagation();
            } else if self.active_input == ActiveTextInput::WindowName {
                self.edit_field_key(ks, cx);
            }
            return;
        }
        if ks.key == "escape" {
            if self.has_open_popover() {
                self.close_popovers();
                cx.notify();
                return;
            }
            self.commit_number_edit(cx);
            self.active_input = ActiveTextInput::None;
            if self.layout.active_modal.is_some() {
                self.close_modal_window(cx);
            }
            if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                let fh = tab.primary_view.read(cx).focus_handle.clone();
                window.focus(&fh, cx);
            }
            cx.notify();
            return;
        }

        if self.active_input == ActiveTextInput::None && self.layout.active_modal.is_none() {
            return;
        }
        self.reset_caret();

        let clip_paste = if (ks.modifiers.control || ks.modifiers.platform)
            && ks.key.eq_ignore_ascii_case("v")
        {
            cx.read_from_clipboard().and_then(|it| it.text())
        } else {
            None
        };

        if self.active_input != ActiveTextInput::None
            && !matches!(self.active_input, ActiveTextInput::NumberField(_))
        {
            self.edit_field_key(ks, cx);
            return;
        }

        if let ActiveTextInput::NumberField(field_id) = self.active_input {
            self.handle_number_key(field_id, ks, clip_paste, cx);
            cx.stop_propagation();
        }
    }
}
