use super::*;

impl Workbench {
    pub(in crate::shell) fn number_value_text(&self, field: &str) -> String {
        match field {
            "ns-port" => self.draft_state.draft_session_port.to_string(),
            "ns-default-ssh-port" => self.draft_state.draft_default_ssh_port.to_string(),
            "ns-baud" => self.draft_state.draft_serial.baud_rate.to_string(),
            "ns-proxy-port" => self.proxy_state.draft_proxy_port.to_string(),
            "set-font-size" => format!("{:.0}", self.layout.font_size_px),
            "pref-font-size" => format!("{:.0}", self.preferences_draft.font_size_px),
            "pref-ui-font-size" => self.preferences_draft.ui_font_size.to_string(),
            "pref-scrollback" => self.preferences_draft.scrollback_lines.to_string(),
            "pref-mcp-port" => self.preferences_draft.mcp.port.to_string(),
            "pref-lock-idle" => self.preferences_draft.lock_idle_minutes.to_string(),
            "log-size" => self.log_draft.max_size_mb.to_string(),
            "log-keep" => self.log_draft.keep.to_string(),
            _ => String::new(),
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
        self.input_caret_on = true;
    }

    pub(in crate::shell) fn commit_number_edit(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.number_draft.take() else {
            return;
        };
        if let Ok(value) = draft.text.parse::<f64>() {
            if value.is_finite() && value >= 0.0 {
                match draft.field {
                    "log-size" => {
                        self.log_draft.max_size_mb = value.floor().clamp(0.0, 1024.0) as u32
                    }
                    "log-keep" => self.log_draft.keep = value.floor().clamp(0.0, 20.0) as u32,
                    "ns-port" => {
                        self.draft_state.draft_session_port =
                            value.floor().clamp(1.0, 65535.0) as u16
                    }
                    "ns-default-ssh-port" => {
                        self.draft_state.draft_default_ssh_port =
                            value.floor().clamp(1.0, 65535.0) as u16
                    }
                    "ns-proxy-port" => {
                        self.proxy_state.draft_proxy_port = value.floor().clamp(1.0, 65535.0) as u16
                    }
                    "ns-baud" => {
                        self.draft_state.draft_serial.baud_rate =
                            value.floor().clamp(1.0, 4_000_000.0) as u32
                    }
                    "set-font-size" => self.update_terminal_font_size(
                        value.round().clamp(10.0, 24.0) as f32 - self.layout.font_size_px,
                        cx,
                    ),
                    "pref-ui-font-size" => {
                        self.preferences_draft.ui_font_size = value.round().clamp(10.0, 16.0) as u32
                    }
                    "pref-lock-idle" => {
                        self.preferences_draft.lock_idle_minutes =
                            value.floor().clamp(0.0, 1440.0) as u32
                    }
                    "pref-mcp-port" => {
                        self.preferences_draft.mcp.port = value.floor().clamp(1.0, 65535.0) as u16
                    }
                    "pref-scrollback" => {
                        self.preferences_draft.scrollback_lines =
                            value.floor().clamp(1_000.0, 200_000.0) as u32
                    }
                    "pref-font-size" => {
                        self.preferences_draft.font_size_px = value.round().clamp(10.0, 24.0) as f32
                    }
                    _ => {}
                }
            }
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
            match field {
                "ns-port" => {
                    self.draft_state.draft_session_port =
                        (i32::from(self.draft_state.draft_session_port) + delta)
                            .clamp(1, i32::from(u16::MAX)) as u16
                }
                "ns-default-ssh-port" => {
                    self.draft_state.draft_default_ssh_port =
                        (i32::from(self.draft_state.draft_default_ssh_port) + delta).clamp(1, 65535)
                            as u16
                }
                "ns-baud" => {
                    self.draft_state.draft_serial.baud_rate =
                        (i64::from(self.draft_state.draft_serial.baud_rate)
                            + i64::from(delta) * 1200)
                            .clamp(1, 4_000_000) as u32
                }
                "set-font-size" => self.update_terminal_font_size(delta as f32, cx),
                "pref-font-size" => {
                    self.preferences_draft.font_size_px =
                        (self.preferences_draft.font_size_px + delta as f32).clamp(10.0, 24.0)
                }
                "pref-ui-font-size" => {
                    self.preferences_draft.ui_font_size =
                        (self.preferences_draft.ui_font_size as i32 + delta).clamp(10, 16) as u32
                }
                "pref-lock-idle" => {
                    self.preferences_draft.lock_idle_minutes =
                        (i64::from(self.preferences_draft.lock_idle_minutes) + i64::from(delta))
                            .clamp(0, 1440) as u32
                }
                "pref-mcp-port" => {
                    self.preferences_draft.mcp.port =
                        (i32::from(self.preferences_draft.mcp.port) + delta).clamp(1, 65535) as u16
                }
                "pref-scrollback" => {
                    self.preferences_draft.scrollback_lines =
                        (i64::from(self.preferences_draft.scrollback_lines)
                            + i64::from(delta) * 1000)
                            .clamp(1_000, 200_000) as u32
                }
                "ns-proxy-port" => {
                    self.proxy_state.draft_proxy_port =
                        (i32::from(self.proxy_state.draft_proxy_port) + delta).clamp(1, 65535)
                            as u16
                }
                "log-size" => {
                    self.log_draft.max_size_mb =
                        (self.log_draft.max_size_mb as i32 + delta).clamp(0, 1024) as u32
                }
                "log-keep" => {
                    self.log_draft.keep = (self.log_draft.keep as i32 + delta).clamp(0, 20) as u32
                }
                _ => {}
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
        if self.active_input != field || self.edit_field != field {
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
        field: ActiveTextInput,
        text: &str,
        display: &str,
    ) -> gpui::Div {
        let ui = &self.theme.ui;
        let focused = self.active_input == field;
        let (anchor, cursor) = self.edit_selection(field, text);
        let lo = anchor.min(cursor);
        let hi = anchor.max(cursor);
        term_ui::render_editable_text(
            text,
            display,
            focused,
            cursor,
            (lo != hi).then_some((lo, hi)),
            self.input_caret_on,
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
                    this.input_caret_on = true;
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
                    let previous = this.edit_field == field && this.active_input == field;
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
                    this.input_caret_on = true;
                    cx.notify();
                });
            },
            move |pos, cx| {
                let byte =
                    drag_offsets[(pos / PASSWORD_MASK.len_utf8()).min(drag_offsets.len() - 1)];
                drag_entity.update(cx, |this, cx| {
                    if this.edit_dragging && this.edit_field == field {
                        this.edit_cursor = byte;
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
        let lo = anchor.min(cursor);
        let hi = anchor.max(cursor);
        let cmd = ks.modifiers.control || ks.modifiers.platform;
        let name = ks.key.to_ascii_lowercase();
        if cmd && name == "a" {
            self.edit_anchor = 0;
            self.edit_cursor = text.len();
        } else if cmd && (name == "c" || name == "x") {
            if lo != hi
                && !matches!(
                    self.active_input,
                    ActiveTextInput::LockPassword
                        | ActiveTextInput::LockConfirm
                        | ActiveTextInput::LockCurrent
                        | ActiveTextInput::SshPassword
                        | ActiveTextInput::ProxyTestPassword
                        | ActiveTextInput::NewSessionPassword
                        | ActiveTextInput::JumpHostPassword
                )
            {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text[lo..hi].to_owned()));
                if name == "x" {
                    text.replace_range(lo..hi, "");
                    self.edit_cursor = lo;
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
                    } else {
                        if cmd {
                            term_ui::previous_word(&text, cursor)
                        } else {
                            term_ui::previous_grapheme(&text, cursor)
                        }
                    }
                }
                "right" | "arrowright" => {
                    if lo != hi && !ks.modifiers.shift {
                        hi
                    } else {
                        if cmd {
                            term_ui::next_word(&text, cursor)
                        } else {
                            term_ui::next_grapheme(&text, cursor)
                        }
                    }
                }
                "home" => text[..cursor].rfind('\n').map_or(0, |i| i + 1),
                "end" => text[cursor..].find('\n').map_or(text.len(), |i| cursor + i),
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
                let value = value.lines().next().unwrap_or("").to_owned();
                if matches!(
                    self.active_input,
                    ActiveTextInput::SshPassword
                        | ActiveTextInput::ProxyTestPassword
                        | ActiveTextInput::NewSessionPassword
                        | ActiveTextInput::JumpHostPassword
                ) && text.len() - (hi - lo) + value.len() > 4096
                {
                    cx.stop_propagation();
                    return;
                }
                if matches!(
                    self.active_input,
                    ActiveTextInput::TerminalFont | ActiveTextInput::UiFont
                ) && (text.len() - (hi - lo) + value.len() > 256
                    || value.chars().any(char::is_control))
                {
                    cx.stop_propagation();
                    return;
                }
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
        self.ime_set_text(cx, std::mem::take(&mut *text));
        self.ime_marked = None;
        self.input_caret_on = true;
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
        self.input_caret_on = true;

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

impl Workbench {}
