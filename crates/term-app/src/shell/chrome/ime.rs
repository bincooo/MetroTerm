//! Native text input / IME bridge for the workbench and its dialog windows.
//! Tunnel draft fields are read and updated through the Tunnels panel entity.
use super::*;
use gpui::{EntityInputHandler, UTF16Selection};
use std::ops::Range;
use term_ui::{
    byte_to_utf16, clamped_caret_bounds, commit_ime_edit, estimated_text_width,
    ime_replacement_range, utf16_range, utf16_to_byte,
};
use zeroize::Zeroize as _;

pub(in crate::shell) use term_ui::create_ime_anchor as anchor;

impl ActiveTextInput {
    /// Session and proxy credentials: held in `Zeroizing` buffers, wiped before
    /// being overwritten and capped at 4096 bytes.
    pub(in crate::shell) fn is_credential(self) -> bool {
        matches!(
            self,
            Self::SshPassword
                | Self::ProxyTestPassword
                | Self::NewSessionPassword
                | Self::JumpHostPassword
        )
    }

    /// Every password field. Their values are never handed to the platform
    /// text system or copied to the clipboard.
    pub(in crate::shell) fn is_password(self) -> bool {
        self.is_credential()
            || matches!(
                self,
                Self::LockPassword | Self::LockConfirm | Self::LockCurrent
            )
    }

    /// Whether replacing `removed` of the `len` bytes in this field with
    /// `inserted` keeps it within its limits.
    pub(in crate::shell) fn accepts_edit(self, len: usize, removed: usize, inserted: &str) -> bool {
        let new_len = || len - removed + inserted.len();
        match self {
            Self::TerminalFont | Self::UiFont => {
                new_len() <= 256 && !inserted.chars().any(char::is_control)
            }
            _ => !self.is_credential() || new_len() <= 4096,
        }
    }
}

/// Shared field mapping for the immutable and mutable text accessors below.
macro_rules! ime_text_match {
    ($this:ident, $field:ident, $($ref:tt)*) => {
        match $field {
            ActiveTextInput::PaletteSearch => Some($($ref)* $this.palette_query),
            ActiveTextInput::NewSessionName => Some($($ref)* $this.draft_state.draft_session_name),
            ActiveTextInput::SnippetTitle => Some($($ref)* $this.snippet_draft_title),
            ActiveTextInput::SnippetCommand => Some($($ref)* $this.snippet_draft_command),
            ActiveTextInput::NewSessionHost => Some($($ref)* $this.draft_state.draft_session_host),
            ActiveTextInput::NewSessionTerm => Some($($ref)* $this.draft_state.draft_session_term),
            ActiveTextInput::NewSessionUser => Some($($ref)* $this.draft_state.draft_session_user),
            ActiveTextInput::NewSessionIdentityFile => Some($($ref)* $this.draft_state.draft_identity_file),
            ActiveTextInput::NewSessionDefaultShell => Some($($ref)* $this.draft_state.draft_default_shell),
            ActiveTextInput::NewSessionProxyHost => Some($($ref)* $this.proxy_state.draft_proxy_host),
            ActiveTextInput::NewSessionProxyUser => Some($($ref)* $this.proxy_state.draft_proxy_username),
            ActiveTextInput::NewSessionPassword => Some($($ref)* *$this.draft_state.draft_ssh_password),
            ActiveTextInput::JumpHostHost => Some($($ref)* $this.draft_state.jump_host),
            ActiveTextInput::JumpHostUser => Some($($ref)* $this.draft_state.jump_user),
            ActiveTextInput::JumpHostPort => Some($($ref)* $this.draft_state.jump_port),
            ActiveTextInput::JumpHostPassword => Some($($ref)* *$this.draft_state.jump_password),
            ActiveTextInput::JumpHostIdentityFile => Some($($ref)* $this.draft_state.jump_identity_file),
            ActiveTextInput::ProxyTestPassword => Some($($ref)* *$this.proxy_state.proxy_test_password),
            ActiveTextInput::GlobalProxyTestTarget => Some($($ref)* $this.proxy_state.global_proxy_test_target),
            ActiveTextInput::WindowName => Some($($ref)* $this.window_name_draft),
            ActiveTextInput::LockPassword => Some($($ref)* $this.lock_state.lock_password),
            ActiveTextInput::LockConfirm => Some($($ref)* $this.lock_state.lock_confirm),
            ActiveTextInput::LockCurrent => Some($($ref)* $this.lock_state.lock_current),
            ActiveTextInput::SshPassword => Some($($ref)* *$this.ssh_password),
            ActiveTextInput::LogPath => Some($($ref)* $this.log_draft.path),
            _ => None,
        }
    };
}

impl Workbench {
    pub(in crate::shell) fn ime_text(&self, cx: &App) -> Option<String> {
        self.ime_text_for(self.active_input, cx)
    }
    /// Text backing a specific editable field, independent of which field is
    /// currently focused. Used to render fields other than the active one.
    pub(in crate::shell) fn ime_text_for(
        &self,
        field: ActiveTextInput,
        cx: &App,
    ) -> Option<String> {
        match field {
            ActiveTextInput::TunnelName => Some(self.tunnels_panel.read(cx).draft().name.clone()),
            ActiveTextInput::TunnelBind => {
                Some(self.tunnels_panel.read(cx).draft().bind_host.clone())
            }
            ActiveTextInput::TunnelBindPort => {
                Some(self.tunnels_panel.read(cx).draft().bind_port.clone())
            }
            ActiveTextInput::TunnelTarget => {
                Some(self.tunnels_panel.read(cx).draft().target_host.clone())
            }
            ActiveTextInput::TunnelTargetPort => {
                Some(self.tunnels_panel.read(cx).draft().target_port.clone())
            }
            ActiveTextInput::TerminalFont => Some(
                self.preferences_draft
                    .terminal_font
                    .as_deref()
                    .unwrap_or("")
                    .to_string(),
            ),
            ActiveTextInput::UiFont => Some(
                self.preferences_draft
                    .ui_font
                    .as_deref()
                    .unwrap_or("")
                    .to_string(),
            ),
            other => ime_text_match!(self, other, &).cloned(),
        }
    }
    pub(in crate::shell) fn ime_set_text(&mut self, cx: &mut Context<Self>, text: String) {
        let field = self.active_input;
        match field {
            ActiveTextInput::TunnelName => {
                self.tunnels_panel.update(cx, |panel, pcx| {
                    panel.draft_mut().name = text;
                    pcx.notify();
                });
                return;
            }
            ActiveTextInput::TunnelBind => {
                self.tunnels_panel.update(cx, |panel, pcx| {
                    panel.draft_mut().bind_host = text;
                    pcx.notify();
                });
                return;
            }
            ActiveTextInput::TunnelBindPort => {
                self.tunnels_panel.update(cx, |panel, pcx| {
                    panel.draft_mut().bind_port = text;
                    pcx.notify();
                });
                return;
            }
            ActiveTextInput::TunnelTarget => {
                self.tunnels_panel.update(cx, |panel, pcx| {
                    panel.draft_mut().target_host = text;
                    pcx.notify();
                });
                return;
            }
            ActiveTextInput::TunnelTargetPort => {
                self.tunnels_panel.update(cx, |panel, pcx| {
                    panel.draft_mut().target_port = text;
                    pcx.notify();
                });
                return;
            }
            ActiveTextInput::TerminalFont => {
                self.preferences_draft.terminal_font = Some(text);
                return;
            }
            ActiveTextInput::UiFont => {
                self.preferences_draft.ui_font = Some(text);
                return;
            }
            _ => {}
        }
        if field.is_credential()
            && let Some(target) = ime_text_match!(self, field, &mut)
        {
            target.zeroize();
        }
        if let Some(target) = ime_text_match!(self, field, &mut) {
            *target = text;
        }
    }
    fn ime_marked_utf16(&self, cx: &App) -> Option<Range<usize>> {
        if self.ime_field != self.active_input {
            return None;
        }
        let text = self.ime_text(cx)?;
        let r = self.ime_marked.as_ref()?;
        Some(byte_to_utf16(&text, r.start)..byte_to_utf16(&text, r.end))
    }
    fn ime_replace(
        &mut self,
        range: Option<Range<usize>>,
        replacement: &str,
        marked: bool,
        new_selection: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = self.ime_text(&*cx) else {
            return;
        };
        let field = self.active_input;
        let marked_range = (self.ime_field == field)
            .then(|| self.ime_marked.clone())
            .flatten();
        let replace = ime_replacement_range(
            &current,
            range,
            marked_range,
            self.edit_selection(field, &current),
        );
        let clean = replacement.lines().next().unwrap_or("");
        if !field.accepts_edit(current.len(), replace.end - replace.start, clean) {
            return;
        }
        let mut updated = current;
        let Some(edit) = commit_ime_edit(&mut updated, replace, clean, marked, new_selection)
        else {
            return;
        };
        self.ime_set_text(cx, updated);
        self.edit_field = field;
        self.edit_cursor = edit.cursor;
        self.edit_anchor = edit.anchor;
        self.ime_field = field;
        self.ime_marked = edit.marked;
        self.input_caret_on = true;
        cx.notify();
    }
}

impl EntityInputHandler for Workbench {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.active_input.is_password() {
            return None;
        }
        let text = self.ime_text(&*cx)?;
        let r = utf16_range(&text, range);
        *adjusted = Some(byte_to_utf16(&text, r.start)..byte_to_utf16(&text, r.end));
        Some(text[r].to_string())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let text = self.ime_text(&*cx)?;
        let (anchor, cursor) = self.edit_selection(self.active_input, &text);
        Some(UTF16Selection {
            range: byte_to_utf16(&text, anchor.min(cursor))
                ..byte_to_utf16(&text, anchor.max(cursor)),
            reversed: cursor < anchor,
        })
    }
    fn marked_text_range(&self, _: &mut Window, cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.ime_marked_utf16(&*cx)
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.ime_marked = None;
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_replace(r, text, false, None, cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_replace(r, text, true, selection, cx);
    }
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let text = self.ime_text(&*cx)?;
        let byte = utf16_to_byte(&text, range.start);
        // A private key path is shown in clear text in the password prompt.
        let is_masked = self.active_input.is_password()
            && !(self.active_input == ActiveTextInput::SshPassword
                && self
                    .ssh_password_prompt
                    .as_ref()
                    .is_some_and(|(_, _, prompt)| {
                        matches!(prompt.kind, SessionAuthPromptKind::PrivateKeyPath)
                    }));
        let visible_index = if is_masked {
            masked_offset(&text, byte)
        } else {
            byte
        };
        if let Some(geometry) = self
            .text_viewports
            .borrow()
            .get(&self.active_input)
            .and_then(|view| view.bounds_for_index(visible_index))
        {
            return Some(geometry);
        }
        let line = text[..byte].rsplit('\n').next().unwrap_or("");
        let label = match self.active_input {
            ActiveTextInput::NewSessionName => 36.0,
            ActiveTextInput::NewSessionHost => 76.0,
            ActiveTextInput::NewSessionUser => 48.0,
            _ => 8.0,
        };
        Some(clamped_caret_bounds(
            bounds,
            point(px(label + estimated_text_width(line)), px(4.0)),
            px(18.0),
        ))
    }
    fn character_index_for_point(
        &mut self,
        _: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
    fn text_length_utf16(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        Some(self.ime_text(&*cx)?.encode_utf16().count())
    }
}

impl EntityInputHandler for MetroDialogWindow {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        a: &mut Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        self.workbench
            .update(cx, |v, c| v.text_for_range(r, a, w, c))
    }
    fn selected_text_range(
        &mut self,
        ignore: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        self.workbench
            .update(cx, |v, c| v.selected_text_range(ignore, w, c))
    }
    fn marked_text_range(&self, _: &mut Window, cx: &mut Context<Self>) -> Option<Range<usize>> {
        let wb = self.workbench.read(cx);
        wb.ime_marked_utf16(&*cx)
    }
    fn unmark_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.workbench.update(cx, |v, c| v.unmark_text(w, c));
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workbench
            .update(cx, |v, c| v.replace_text_in_range(r, text, w, c));
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        sel: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workbench.update(cx, |v, c| {
            v.replace_and_mark_text_in_range(r, text, sel, w, c)
        });
    }
    fn bounds_for_range(
        &mut self,
        r: Range<usize>,
        b: Bounds<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.workbench
            .update(cx, |v, c| v.bounds_for_range(r, b, w, c))
    }
    fn character_index_for_point(
        &mut self,
        _: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
    fn text_length_utf16(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        self.workbench.update(cx, |v, c| v.text_length_utf16(w, c))
    }
}
