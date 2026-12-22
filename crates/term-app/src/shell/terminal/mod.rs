use super::*;

pub(in crate::shell) mod export;
pub(in crate::shell) mod panel;

impl Workbench {
    pub(in crate::shell) fn append_terminal_selection_to_sender(
        &mut self,
        view: &Entity<TerminalView>,
        cx: &mut Context<Self>,
    ) {
        if self.lock_state.lock_view.is_some() {
            return;
        }
        let Some(length) = view.read(cx).selected_text_len() else {
            return;
        };
        // Selection can represent the entire retained scrollback; never copy it
        // wholesale into the interactive Sender editor without an explicit bound.
        const MAX_SENDER_SELECTION_BYTES: usize = 1024 * 1024;
        let (buffer_len, ends_with_newline) = self.sender_panel.read(cx).buffer_len_and_newline();
        let separator = usize::from(buffer_len > 0 && !ends_with_newline);
        if buffer_len.saturating_add(separator).saturating_add(length) > MAX_SENDER_SELECTION_BYTES
        {
            self.status_message =
                i18n("Selection was not added: Sender limit is 1 MiB.").to_string();
            cx.notify();
            return;
        }
        if let Some(text) = view.read(cx).selected_text() {
            if !self.sender_append_selection(&text, cx) {
                self.status_message =
                    i18n("Selection was not added: Sender limit is 1 MiB.").to_string();
                cx.notify();
                return;
            }
            self.layout.footer_sender_visible = true;
            self.layout.footer_upper_collapsed = false;
            self.status_message = i18n("Selection added to Sender").to_string();
            cx.notify();
        }
    }

    fn copy_terminal_context_line(&mut self, view: &Entity<TerminalView>, cx: &mut Context<Self>) {
        let terminal = view.read(cx);
        let Some((row, expected)) = terminal
            .context_line_row
            .zip(terminal.context_line_frame.clone())
        else {
            return;
        };
        let session = terminal.session.clone();
        let id = terminal.tab_id.clone();
        let reply = session.capture_logical_line(expected.clone(), row);
        cx.spawn(async move |weak: gpui::WeakEntity<Self>, cx| {
            let result = reply.recv().await;
            let _ = weak.update(cx, |this, cx| {
                if this.lock_state.lock_view.is_some() || !this.tabs.iter().any(|tab| tab.id == id)
                {
                    return;
                }
                if let Ok(Ok(text)) = result
                    && expected.same_viewport_row(&session.snapshot(), row)
                {
                    if !text.is_empty() {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    }
                } else {
                    this.status_message = i18n("Line could not be captured; try again.").to_owned();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(in crate::shell) fn handle_terminal_text_context_action(
        &mut self,
        action: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lock_state.lock_view.is_some() {
            self.close_popovers();
            return;
        }
        // Reuse the tab actions so exports, splitting and connection lifecycle keep
        // the same target, security checks, and focus behavior as the tab menu.
        if let Some(tab_action) = match action {
            8 => Some(10),
            9 => Some(11),
            10 => Some(12),
            12 => Some(5),
            13 => Some(6),
            14 => Some(2),
            15 => Some(3),
            _ => None,
        } {
            self.handle_terminal_tab_context_action(tab_action, window, cx);
            return;
        }
        if action == 11 {
            let profile = self
                .terminal_context_target
                .as_ref()
                .and_then(|id| self.tabs.iter().find(|tab| &tab.id == id))
                .map(|tab| tab.profile.clone());
            self.close_popovers();
            if let Some(profile) = profile {
                self.spawn_tab_from_profile(profile, cx);
                if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                    window.focus(&tab.primary_view.read(cx).focus_handle.clone(), cx);
                }
            }
            cx.notify();
            return;
        }
        let view = self
            .terminal_context_target
            .as_ref()
            .and_then(|id| self.tabs.iter().find(|tab| &tab.id == id))
            .map(|tab| tab.primary_view.clone());
        self.close_popovers();
        let Some(view) = view else {
            return;
        };
        if action == 3 {
            self.copy_terminal_context_line(&view, cx);
            let focus = view.read(cx).focus_handle.clone();
            window.focus(&focus, cx);
            return;
        }
        if action == 5 {
            self.append_terminal_selection_to_sender(&view, cx);
            let focus = view.read(cx).focus_handle.clone();
            window.focus(&focus, cx);
            return;
        }
        view.update(cx, |terminal, tcx| {
            match action {
                0 => {
                    terminal.copy_selection(tcx);
                }
                1 => terminal.paste_from_clipboard(tcx),
                2 => {
                    if let Some(text) = terminal.selected_text() {
                        terminal.session.send_paste(text);
                    }
                }
                4 => terminal.select_all_retained(tcx),
                6 => terminal.toggle_find(tcx),
                7 => {
                    terminal.clear_selection();
                    terminal.picked_abs_line = None;
                    terminal.session.clear_scrollback();
                }
                _ => {}
            }
            window.focus(&terminal.focus_handle, tcx);
            tcx.notify();
        });
        cx.notify();
    }

    pub(in crate::shell) fn handle_terminal_tab_context_action(
        &mut self,
        action: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.terminal_context_target.clone() else {
            return;
        };
        let Some(idx) = self.tabs.iter().position(|tab| tab.id == id) else {
            self.close_popovers();
            return;
        };
        let group = self
            .terminal_split
            .as_ref()
            .and_then(|tree| tree.group(&id))
            .unwrap_or_default();
        self.close_popovers();
        match action {
            0 => self.ask_window_dialog(WindowDialog::RenameTab(idx), window, cx),
            1 => {
                let tab = &mut self.tabs[idx];
                tab.title = tab.default_title.clone();
                let title = tab.title.clone();
                tab.primary_view
                    .update(cx, |view, _| view.title = title.clone());
                self.status_message = i18n_args("Restored tab name {title}", &[("title", &title)]);
            }
            2 | 3 => {
                self.activate_terminal_tab(idx, cx);
                self.split_terminal(action == 3, window, cx);
            }
            4 => self.move_tab_to_new_pane(&id, window, cx),
            5 => {
                self.tabs[idx].primary_view.read(cx).session.reconnect();
                self.status_message =
                    i18n_args("Reconnecting {title}…", &[("title", &self.tabs[idx].title)]);
            }
            6 => {
                self.tabs[idx].primary_view.read(cx).session.disconnect();
                self.status_message =
                    i18n_args("Disconnected {title}", &[("title", &self.tabs[idx].title)]);
            }
            7 => self.request_close_tabs(vec![id], window, cx),
            8 => self.request_close_tabs(
                group.into_iter().filter(|other| other != &id).collect(),
                window,
                cx,
            ),
            9 => self.request_close_tabs(group, window, cx),
            10..=13 => {
                self.activate_terminal_tab(idx, cx);
                let kind = match action {
                    10 => ExportKind::Selection,
                    11 => ExportKind::Retained,
                    12 => ExportKind::RetainedAnsi,
                    _ => ExportKind::Profile,
                };
                self.save_terminal_text(kind, window, cx);
            }
            _ => {}
        }
        if self.dialog_state.window_dialog.is_none() {
            if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                let fh = tab.primary_view.read(cx).focus_handle.clone();
                window.focus(&fh, cx);
            }
        }
        cx.notify();
    }
}
