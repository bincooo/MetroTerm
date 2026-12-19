use super::*;

impl Workbench {
    pub(in crate::shell) fn number_value_text(&self, field: &str) -> String {
        match field {
            "sender-count" => self.sender.repeat_count.to_string(),
            "sender-interval" => self.sender.interval_value_and_unit().0,
            "ns-port" => self.draft_session_port.to_string(),
            "ns-default-ssh-port" => self.draft_default_ssh_port.to_string(),
            "ns-baud" => self.draft_serial.baud_rate.to_string(),
            "ns-proxy-port" => self.draft_proxy_port.to_string(),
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
                    "sender-count" => {
                        self.sender.repeat_count = value.floor().clamp(1.0, 9999.0) as u32
                    }
                    "sender-interval" => self.sender.set_interval_input(value),
                    "log-size" => {
                        self.log_draft.max_size_mb = value.floor().clamp(0.0, 1024.0) as u32
                    }
                    "log-keep" => self.log_draft.keep = value.floor().clamp(0.0, 20.0) as u32,
                    "ns-port" => self.draft_session_port = value.floor().clamp(1.0, 65535.0) as u16,
                    "ns-default-ssh-port" => {
                        self.draft_default_ssh_port = value.floor().clamp(1.0, 65535.0) as u16
                    }
                    "ns-proxy-port" => {
                        self.draft_proxy_port = value.floor().clamp(1.0, 65535.0) as u16
                    }
                    "ns-baud" => {
                        self.draft_serial.baud_rate = value.floor().clamp(1.0, 4_000_000.0) as u32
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
                "sender-count" => self.sender.step_repeat(delta),
                "sender-interval" => self.sender.step_interval(delta),
                "ns-port" => {
                    self.draft_session_port = (i32::from(self.draft_session_port) + delta)
                        .clamp(1, i32::from(u16::MAX))
                        as u16
                }
                "ns-default-ssh-port" => {
                    self.draft_default_ssh_port =
                        (i32::from(self.draft_default_ssh_port) + delta).clamp(1, 65535) as u16
                }
                "ns-baud" => {
                    self.draft_serial.baud_rate =
                        (i64::from(self.draft_serial.baud_rate) + i64::from(delta) * 1200)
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
                    self.draft_proxy_port =
                        (i32::from(self.draft_proxy_port) + delta).clamp(1, 65535) as u16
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
            let decimal =
                field == "sender-interval" && self.sender.granularity == SendGranularity::Line;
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

    pub(in crate::shell) fn init_edit_selection(&mut self) {
        let field = self.active_input;
        if self.edit_field != field {
            let n = self.ime_text().map_or(0, str::len);
            self.edit_field = field;
            self.edit_cursor = if field == ActiveTextInput::SenderEditor {
                self.sender_cursor.min(n)
            } else {
                n
            };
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
        if !focused || text != display {
            let result = div().child(
                if text.is_empty() {
                    tr_legacy(display)
                } else {
                    display
                }
                .to_owned(),
            );
            return if text.is_empty() && !display.is_empty() {
                result.text_color(to_hsla(ui.placeholder))
            } else {
                result
            };
        }
        let (anchor, cursor) = self.edit_selection(field, text);
        let lo = anchor.min(cursor);
        let hi = anchor.max(cursor);
        render_form_text(
            text.to_owned(),
            cursor,
            (lo != hi).then_some((lo, hi)),
            self.input_caret_on,
            to_hsla(ui.ink),
            to_hsla(ui.caret),
            to_hsla(ui.control_focus),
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
        // Sender has one independently measured hitbox per line; never share its
        // probe across lines, and let its editor's own scroll handle do scrolling.
        let viewport = if field == ActiveTextInput::SenderEditor {
            metroterm_ui::TextViewport::default()
        } else {
            self.text_viewports
                .borrow_mut()
                .entry(field)
                .or_default()
                .clone()
        };
        let cursor = if field == ActiveTextInput::SenderEditor || self.active_input != field {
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
        metroterm_ui::create_scrolling_text_hitbox(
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
                            this.edit_cursor = this.ime_text().map_or(0, str::len);
                        }
                        if field == ActiveTextInput::SenderEditor {
                            this.sender_cursor = this.edit_cursor;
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
                            if field == ActiveTextInput::SenderEditor {
                                this.sender_cursor = this.edit_cursor;
                            }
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
        metroterm_ui::create_scrolling_text_hitbox(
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
                        this.edit_cursor = this.ime_text().map_or(0, str::len);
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

    pub(in crate::shell) fn edit_sender_line(
        &self,
        line: &str,
        start: usize,
        is_cursor_line: bool,
    ) -> gpui::Div {
        let (anchor, cursor) =
            self.edit_selection(ActiveTextInput::SenderEditor, &self.sender.buffer);
        let lo = anchor.min(cursor);
        let hi = anchor.max(cursor);
        let end = start + line.len();
        let selection = (self.active_input == ActiveTextInput::SenderEditor
            && lo < hi
            && lo < end
            && hi > start)
            .then_some((
                lo.saturating_sub(start).min(line.len()),
                hi.saturating_sub(start).min(line.len()),
            ));
        let at = cursor.saturating_sub(start).min(line.len());
        render_form_text(
            line.to_owned(),
            at,
            selection,
            is_cursor_line && lo == hi && self.input_caret_on,
            to_hsla(self.theme.ui.ink),
            to_hsla(self.theme.ui.caret),
            to_hsla(self.theme.ui.control_focus),
        )
    }

    /// Handles selection and editing in the native single- and multi-line fields.
    pub(in crate::shell) fn edit_field_key(
        &mut self,
        ks: &gpui::Keystroke,
        cx: &mut Context<Self>,
    ) {
        self.init_edit_selection();
        let Some(text) = self.ime_text().map(str::to_owned) else {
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
                            metroterm_ui::previous_word(&text, cursor)
                        } else {
                            metroterm_ui::previous_grapheme(&text, cursor)
                        }
                    }
                }
                "right" | "arrowright" => {
                    if lo != hi && !ks.modifiers.shift {
                        hi
                    } else {
                        if cmd {
                            metroterm_ui::next_word(&text, cursor)
                        } else {
                            metroterm_ui::next_grapheme(&text, cursor)
                        }
                    }
                }
                "home" => text[..cursor].rfind('\n').map_or(0, |i| i + 1),
                "end" => text[cursor..].find('\n').map_or(text.len(), |i| cursor + i),
                _ if self.active_input == ActiveTextInput::SenderEditor => {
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
                _ => cursor,
            };
            if !ks.modifiers.shift {
                self.edit_anchor = next;
            }
            self.edit_cursor = next;
        } else {
            let replacement = if cmd && name == "v" {
                cx.read_from_clipboard().and_then(|v| v.text())
            } else if !cmd
                && !ks.modifiers.alt
                && name == "enter"
                && self.active_input == ActiveTextInput::SenderEditor
            {
                Some("\n".to_owned())
            } else if !cmd
                && !ks.modifiers.alt
                && name == "tab"
                && self.active_input == ActiveTextInput::SenderEditor
            {
                Some("  ".to_owned())
            } else if !cmd && !ks.modifiers.alt {
                ks.key_char.clone()
            } else {
                None
            };
            if let Some(value) = replacement {
                let value = if self.active_input == ActiveTextInput::SenderEditor {
                    value.replace("\r\n", "\n").replace('\r', "\n")
                } else {
                    value.lines().next().unwrap_or("").to_owned()
                };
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
                        metroterm_ui::previous_word(&text, cursor)
                    } else {
                        metroterm_ui::previous_grapheme(&text, cursor)
                    })..cursor
                } else {
                    cursor..(if cmd {
                        metroterm_ui::next_word(&text, cursor)
                    } else {
                        metroterm_ui::next_grapheme(&text, cursor)
                    })
                };
                self.edit_cursor = range.start;
                self.edit_anchor = range.start;
                text.replace_range(range, "");
            }
        }
        let secret_field = matches!(
            self.active_input,
            ActiveTextInput::SshPassword
                | ActiveTextInput::ProxyTestPassword
                | ActiveTextInput::NewSessionPassword
                | ActiveTextInput::JumpHostPassword
        );
        if let Some(target) = self.ime_text_mut() {
            if secret_field {
                target.zeroize();
            }
            *target = std::mem::take(&mut *text);
        }
        if self.active_input == ActiveTextInput::SenderEditor {
            self.sender_cursor = self.edit_cursor;
        }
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
        if matches!(self.window_dialog, Some(WindowDialog::Exit)) {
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
        if self.window_dialog.is_some() {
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
        if self.explorer_dialog.is_some() {
            if ks.key == "escape" {
                self.explorer_dialog = None;
                self.active_input = ActiveTextInput::None;
                cx.notify();
            } else if ks.key == "enter" || ks.key == "return" {
                self.submit_explorer_dialog(window, cx);
            } else if self.active_input == ActiveTextInput::ExplorerName {
                self.edit_field_key(ks, cx);
            }
            cx.stop_propagation();
            return;
        }
        if self.filer_operation.is_some() {
            if ks.key == "escape" {
                self.filer_operation = None;
                self.cancel_remote_batch();
                self.active_input = ActiveTextInput::None;
                cx.notify();
                return;
            }
            if ks.key == "enter" || ks.key == "return" {
                self.submit_filer_operation(cx);
                return;
            }
            if self.active_input == ActiveTextInput::FilerOperation {
                self.edit_field_key(ks, cx);
            }
            return;
        }
        if self.active_input == ActiveTextInput::None
            && self.filer_focus_handle.is_focused(window)
            && self.local_filer_allowed()
            && !self.has_open_popover()
        {
            if ks.key == "f5" {
                self.refresh_filer(cx);
                cx.stop_propagation();
                return;
            }
            if matches!(ks.key.as_str(), "enter" | "return") && self.filer.selected_path.is_some() {
                self.open_filer_selection(cx);
                cx.stop_propagation();
                return;
            }
        }
        if self.active_input == ActiveTextInput::None
            && self.filer_focus_handle.is_focused(window)
            && self.local_filer_allowed()
            && self.filer.selected_path.is_some()
        {
            if matches!(ks.key.as_str(), "up" | "arrowup" | "down" | "arrowdown") {
                let direction = if matches!(ks.key.as_str(), "up" | "arrowup") {
                    -1
                } else {
                    1
                };
                self.filer.move_selection(direction, ks.modifiers.shift);
                if let Some(path) = &self.filer.selected_path {
                    if let Some(index) = self
                        .filer
                        .visible_entries()
                        .iter()
                        .take(250)
                        .position(|entry| &entry.path == path)
                    {
                        self.scroll_filer_v.scroll_to_item(index);
                    }
                }
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if ks.key == "f2" {
                self.begin_filer_operation(FilerOperation::Rename, window, cx);
                return;
            }
            if ks.key == "delete" {
                self.begin_filer_operation(FilerOperation::Delete, window, cx);
                return;
            }
        }
        if ks.key == "escape" {
            if self.active_input == ActiveTextInput::SenderEditor && self.sender.is_running {
                self.sender.stop_run();
                self.status_message =
                    tr("Sender stopped; remaining input was cancelled.").to_owned();
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.has_open_popover() {
                self.close_popovers();
                cx.notify();
                return;
            }
            if self.active_input == ActiveTextInput::FilerSearch {
                self.filer.search_open = false;
                self.filer.search_query.clear();
            }
            if self.active_input == ActiveTextInput::MonitorSearch {
                self.monitor_search_open = false;
                self.monitor_query.clear();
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
            if self.active_input == ActiveTextInput::FilerPath
                && (ks.key == "enter" || ks.key == "return")
            {
                if self
                    .tabs
                    .get(self.active_tab_idx)
                    .is_some_and(|tab| tab.profile.transport == TransportKind::Ssh)
                {
                    let path = self.filer_path_draft.clone();
                    self.active_input = ActiveTextInput::None;
                    self.edit_field = ActiveTextInput::None;
                    self.request_remote_filer(path, cx);
                    cx.notify();
                    return;
                }
                if !self.local_filer_allowed() {
                    self.active_input = ActiveTextInput::None;
                    self.status_message =
                        tr("Switch to a local terminal to access local files.").to_owned();
                    cx.notify();
                    return;
                }
                self.filer.navigate_to(&self.filer_path_draft);
                self.filer_path_draft = self.filer.current_dir.display().to_string();
                self.active_input = ActiveTextInput::None;
                self.edit_field = ActiveTextInput::None;
                cx.notify();
                return;
            }
            if self.active_input == ActiveTextInput::SenderEditor
                && ks.modifiers.control
                && ks.key == "enter"
            {
                self.dispatch_sender(cx);
                return;
            }
            self.edit_field_key(ks, cx);
            return;
        }

        if let ActiveTextInput::NumberField(field_id) = self.active_input {
            self.handle_number_key(field_id, ks, clip_paste, cx);
            cx.stop_propagation();
        }
    }

    /// Stepper palette shared by the workbench and dialog number inputs:
    /// line/focus/background/hover/button-hover/text colors in that order.
    pub(in crate::shell) fn stepper_base_colors(
        dark: bool,
        is_focused: bool,
        box_hovered: bool,
        ui: &UiTokens,
    ) -> (
        gpui::Hsla,
        gpui::Hsla,
        gpui::Hsla,
        gpui::Hsla,
        gpui::Hsla,
        gpui::Hsla,
    ) {
        (
            to_hsla(if dark {
                ui.control_line
            } else {
                ui.sender_field_line
            }),
            to_hsla(ui.control_focus),
            to_hsla(if is_focused || box_hovered {
                ui.control_hover
            } else {
                ui.control_bg
            }),
            to_hsla(ui.control_hover),
            to_hsla(if dark {
                ui.menu_hover
            } else {
                ui.stepper_hover_bg
            }),
            to_hsla(if dark { ui.control_text } else { ui.ink }),
        )
    }

    pub(in crate::shell) fn resolve_stepper_arrow_rgb(
        ui: &UiTokens,
        at_limit: bool,
        is_focused: bool,
        box_hovered: bool,
        btn_hovered: bool,
    ) -> ColorRgba {
        if at_limit {
            ui.stepper_disabled
        } else if btn_hovered {
            ui.ink
        } else if is_focused || box_hovered {
            ui.control_focus
        } else {
            ui.stepper_normal
        }
    }
}

impl Workbench {
    /// Paint the caret over a single shaped text run. Splitting the text at the
    /// insertion point changes fractional glyph rounding and moves the digits.
    pub(in crate::shell) fn render_number_value(
        before: String,
        after: String,
        selection: Option<(usize, usize)>,
        caret_visible: bool,
        text_color: Hsla,
        caret_color: Hsla,
        selection_color: Hsla,
    ) -> gpui::Div {
        let cursor = before.len();
        render_form_text(
            format!("{before}{after}"),
            cursor,
            selection,
            caret_visible,
            text_color,
            caret_color,
            selection_color,
        )
        .pr(px(FORM_CARET_WIDTH))
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn render_metro_number_input(
        &self,
        id_base: &'static str,
        width_px: f32,
        height_px: f32,
        value_text: String,
        unit_suffix: Option<&'static str>,
        at_min: bool,
        at_max: bool,
        is_focused: bool,
        ui: &UiTokens,
        on_step: impl Fn(&mut Self, i32, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let on_step = std::rc::Rc::new(on_step);
        let step_up = on_step.clone();
        let step_dn = on_step.clone();
        let step_wheel = on_step;

        let (value_before, value_after, value_selected) =
            self.number_display_parts(id_base, value_text, is_focused);
        let hover_part = self
            .hovered_stepper
            .and_then(|(id, part)| (id == id_base).then_some(part));
        let box_hovered = hover_part.is_some();
        let up_hovered = hover_part == Some(StepperHoverPart::Up) && !at_max;
        let dn_hovered = hover_part == Some(StepperHoverPart::Down) && !at_min;

        let dark = self.layout.theme_mode == MetroThemeMode::Dark;
        let (line_col, focus_col, bg_col, hover_bg, btn_hover_bg, text_col) =
            Workbench::stepper_base_colors(dark, is_focused, box_hovered, ui);

        // 3-tier stepper arrow colors + live mouse-enter reaction:
        // Tier 1: Disabled (`ui.stepper_disabled`, dim gray when at min/max)
        // Tier 2: Normal (`ui.stepper_normal`, resting unfocused)
        // Tier 3: Focus / Hover (`ui.stepper_focus` bright white when focused or box-hovered,
        //         and pure `#ffffff` `ui.stepper_hover` + `ui.stepper_hover_bg` when hovering Up/Down)
        let up_col = to_hsla(if dark {
            if at_max {
                ui.muted.with_alpha(89)
            } else if up_hovered {
                ui.ink
            } else {
                ui.muted
            }
        } else {
            Self::resolve_stepper_arrow_rgb(ui, at_max, is_focused, box_hovered, up_hovered)
        });
        let dn_col = to_hsla(if dark {
            if at_min {
                ui.muted.with_alpha(89)
            } else if dn_hovered {
                ui.ink
            } else {
                ui.muted
            }
        } else {
            Self::resolve_stepper_arrow_rgb(ui, at_min, is_focused, box_hovered, dn_hovered)
        });

        div()
            .id(SharedString::from(format!("{id_base}-box")))
            .relative()
            .when(
                cfg!(test) && matches!(id_base, "sender-count" | "sender-interval"),
                |el| {
                    #[cfg(test)]
                    {
                        let index = usize::from(id_base == "sender-interval");
                        el.child(crate::shell::settings::settings_button_probe(
                            self.sender_number_bounds[index].clone(),
                        ))
                    }
                    #[cfg(not(test))]
                    {
                        el
                    }
                },
            )
            .w(px(width_px))
            .h(px(height_px))
            .bg(bg_col)
            .border_1()
            .border_color(if is_focused || box_hovered {
                focus_col
            } else {
                line_col
            })
            .hover(move |s| s.border_color(focus_col).bg(hover_bg))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    if this.hovered_stepper.map(|x| x.0) != Some(id_base) {
                        this.hovered_stepper = Some((id_base, StepperHoverPart::Box));
                        cx.notify();
                    }
                } else if this.hovered_stepper.map(|x| x.0) == Some(id_base) {
                    this.hovered_stepper = None;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    this.start_number_edit(id_base, cx);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_scroll(
                cx.listener(move |this, ev: &gpui::ScrollEvent, window, cx| {
                    if this.active_input != ActiveTextInput::NumberField(id_base)
                        || !this.focus_handle.is_focused(window)
                        || !window.is_window_active()
                    {
                        return;
                    }
                    let raw = match ev.delta {
                        gpui::ScrollDelta::Lines(pt) => pt.y,
                        gpui::ScrollDelta::Pixels(pt) => pt.y / px(16.0),
                    };
                    if raw.abs() < 0.05 {
                        return;
                    }
                    let mult = if ev.modifiers.shift { 10 } else { 1 };
                    this.commit_number_edit(cx);
                    if raw > 0.0 && !at_max {
                        step_wheel(this, mult, cx);
                    } else if raw < 0.0 && !at_min {
                        step_wheel(this, -mult, cx);
                    }
                    this.start_number_edit(id_base, cx);
                    cx.stop_propagation();
                }),
            )
            .flex()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .pl(px(6.0))
                    .pr(px(5.0))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .text_size(metroterm_ui::ui_text_size(12.0))
                            .child(self.interactive_edit_value(
                                ActiveTextInput::NumberField(id_base),
                                format!("{}{}", value_before, value_after),
                                0,
                                Self::render_number_value(
                                    value_before,
                                    value_after,
                                    value_selected,
                                    is_focused && self.input_caret_on,
                                    text_col,
                                    to_hsla(ui.caret),
                                    to_hsla(ui.control_focus),
                                ),
                                cx.entity(),
                                self.focus_handle.clone(),
                            )),
                    )
                    .when_some(unit_suffix, |el, unit| {
                        el.child(
                            div()
                                .text_size(metroterm_ui::ui_text_size(11.0))
                                .text_color(to_hsla(ui.muted))
                                .child(unit),
                        )
                    }),
            )
            .child(
                div()
                    .w(px(if dark { 16.0 } else { 18.0 }))
                    .flex_shrink_0()
                    .h_full()
                    .border_l_1()
                    .border_color(line_col)
                    .bg(if dark {
                        gpui::transparent_black()
                    } else {
                        to_hsla(ui.control_hover)
                    })
                    .flex()
                    .flex_col()
                    .child(with_metro_tooltip(
                        div()
                            .id(SharedString::from(format!("{id_base}-up")))
                            .flex_1()
                            .w_full()
                            .bg(if up_hovered {
                                btn_hover_bg
                            } else {
                                gpui::transparent_black()
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(!at_max, |el| {
                                el.cursor_pointer()
                                    .hover(move |s| s.bg(btn_hover_bg))
                                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                        if *hovered {
                                            this.hovered_stepper =
                                                Some((id_base, StepperHoverPart::Up));
                                            cx.notify();
                                        } else if this.hovered_stepper
                                            == Some((id_base, StepperHoverPart::Up))
                                        {
                                            this.hovered_stepper =
                                                Some((id_base, StepperHoverPart::Box));
                                            cx.notify();
                                        }
                                    }))
                                    .on_click(cx.listener(
                                        move |this, ev: &gpui::ClickEvent, window, cx| {
                                            window.focus(&this.focus_handle, cx);
                                            this.commit_number_edit(cx);
                                            let mult = if ev.modifiers().shift { 10 } else { 1 };
                                            step_up(this, mult, cx);
                                            this.start_number_edit(id_base, cx);
                                        },
                                    ))
                            })
                            .when(at_max, |el| el.cursor_default())
                            .child(create_icon(IconName::StepperUp, 9.0, up_col)),
                        tr("Increase (hold Shift ×10)"),
                        ui,
                    ))
                    .child(with_metro_tooltip(
                        div()
                            .id(SharedString::from(format!("{id_base}-dn")))
                            .flex_1()
                            .w_full()
                            .border_t_1()
                            .border_color(line_col)
                            .bg(if dn_hovered {
                                btn_hover_bg
                            } else {
                                gpui::transparent_black()
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(!at_min, |el| {
                                el.cursor_pointer()
                                    .hover(move |s| s.bg(btn_hover_bg))
                                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                        if *hovered {
                                            this.hovered_stepper =
                                                Some((id_base, StepperHoverPart::Down));
                                            cx.notify();
                                        } else if this.hovered_stepper
                                            == Some((id_base, StepperHoverPart::Down))
                                        {
                                            this.hovered_stepper =
                                                Some((id_base, StepperHoverPart::Box));
                                            cx.notify();
                                        }
                                    }))
                                    .on_click(cx.listener(
                                        move |this, ev: &gpui::ClickEvent, window, cx| {
                                            window.focus(&this.focus_handle, cx);
                                            this.commit_number_edit(cx);
                                            let mult = if ev.modifiers().shift { 10 } else { 1 };
                                            step_dn(this, -mult, cx);
                                            this.start_number_edit(id_base, cx);
                                        },
                                    ))
                            })
                            .when(at_min, |el| el.cursor_default())
                            .child(create_icon(IconName::StepperDown, 9.0, dn_col)),
                        tr("Decrease (hold Shift ×10)"),
                        ui,
                    )),
            )
    }
}
