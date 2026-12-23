use super::*;

pub(in crate::shell) mod confirm;
mod connection;
mod folder_picker;
mod proxy;
mod window;

/// Full-window dimming backdrop for an in-window modal; centers its card and
/// swallows clicks so they never reach the surface behind it. Callers attach
/// their own dismissal listeners on top.
pub(in crate::shell) fn modal_backdrop(
    id: impl Into<gpui::ElementId>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .bg(gpui::black().opacity(0.45))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// Bordered, shadowed modal card at a fixed width. Callers add the title bar,
/// body and footer.
pub(in crate::shell) fn modal_card(ui: &UiTokens, width_px: f32) -> gpui::Div {
    div()
        .w(px(width_px))
        .max_w_full()
        .bg(to_hsla(ui.menu_bg))
        .border_1()
        .border_color(to_hsla(ui.window_border))
        .shadow(Workbench::floating_menu_shadows(ui))
        .flex()
        .flex_col()
}

impl MetroDialogWindow {
    #[allow(dead_code)]
    pub(in crate::shell) fn start_mcp_from_settings(&mut self, cx: &mut Context<Self>) {
        self.workbench.update(cx, |wb, wcx| {
            let allow_write = wb.mcp.allow_write;
            wb.start_desktop_mcp(term_mcp::DEFAULT_PORT, allow_write, wcx);
        });
    }

    /// Explicit dialog decision; both paths fail closed and close the approval window.
    pub(in crate::shell) fn mcp_allow_write_from_dialog(&mut self, cx: &mut Context<Self>) {
        self.workbench
            .update(cx, |wb, wcx| wb.mcp_decide_pending_write(true, wcx));
    }

    pub(in crate::shell) fn mcp_deny_write_from_dialog(&mut self, cx: &mut Context<Self>) {
        self.workbench
            .update(cx, |wb, wcx| wb.mcp_deny_pending_write(wcx));
    }

    #[allow(dead_code)]
    pub(in crate::shell) fn stop_mcp_from_settings(&mut self, cx: &mut Context<Self>) {
        self.workbench
            .update(cx, |wb, wcx| wb.stop_read_only_mcp(wcx));
    }

    #[allow(dead_code)]
    pub(in crate::shell) fn copy_mcp_token_from_settings(&mut self, cx: &mut Context<Self>) {
        let token = {
            let wb = self.workbench.read(cx);
            (wb.lock_state.lock_view.is_none()
                && !wb.lock_state.lock_broken
                && wb.mcp.phase == mcp_control::Phase::Running)
                .then(|| wb.mcp.token.to_string())
        };
        if let Some(token) = token {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(token));
        }
    }

    pub(in crate::shell) fn render_snippets_dialog_body(
        &self,
        focus: CaretFocus,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let wb = self.workbench.read(cx);
        let ui = wb.theme.ui;
        let accent = wb.active_accent();
        let active_profile = wb
            .tabs
            .get(wb.active_tab_idx)
            .map(|tab| tab.profile.clone());
        let profile_id = active_profile
            .as_ref()
            .map(|p| p.id.clone())
            .unwrap_or_default();
        let profile_name = active_profile
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| i18n("No active shell").to_owned());
        let snippets = wb
            .snippets
            .iter()
            .filter(|s| s.profile_id == profile_id)
            .cloned()
            .collect::<Vec<_>>();
        let snippet_count = snippets.len();
        let has_profile = !profile_id.is_empty();
        let form_open = self.snippet_add_open;
        let title_value = wb.snippet_draft_title.clone();
        let command_value = wb.snippet_draft_command.clone();
        let add_enabled =
            has_profile && !title_value.trim().is_empty() && !command_value.trim().is_empty();
        let primary_text = to_hsla(term_ui::MetroDesignColors::from_ui(&ui).primary_text);
        let muted = to_hsla(ui.muted);

        create_dialog_body()
            .relative()
            .child(
                create_dialog_content()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .child(
                                // Fixed header: profile identity plus the primary add action.
                                div()
                                    .w_full()
                                    .flex_shrink_0()
                                    .pl(px(30.0))
                                    .pr(px(30.0))
                                    .py(px(10.0))
                                    .border_b_1()
                                    .border_color(to_hsla(ui.line_soft))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex()
                                            .items_start()
                                            .gap(px(10.0))
                                            // Matching 24px leading square keeps the header
                                            // title aligned with the snippet titles below.
                                            .child(
                                                div()
                                                    .w(px(24.0))
                                                    .h(px(24.0))
                                                    .flex_shrink_0()
                                                    .bg(to_hsla(ui.control_hover))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(create_icon(IconName::Terminal, 14.0, to_hsla(accent))),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(1.0))
                                                    .child(
                                                        div()
                                                            .overflow_hidden()
                                                            .whitespace_nowrap()
                                                            .text_size(term_ui::ui_text_size(12.5))
                                                            .text_color(to_hsla(ui.ink))
                                                            .child(if has_profile {
                                                                profile_name.clone()
                                                            } else {
                                                                i18n("No active shell").to_owned()
                                                            }),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(term_ui::ui_text_size(11.0))
                                                            .text_color(to_hsla(ui.muted))
                                                            .child(if has_profile {
                                                                format!("{} · {}", i18n("Snippets"), snippet_count)
                                                            } else {
                                                                i18n("Open a terminal session to manage snippets").to_owned()
                                                            }),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        create_dialog_primary_button("snippet-add-open", &ui)
                                            .when(!has_profile, |button| button.opacity(0.5))
                                            .on_click(cx.listener(|this, _, window, dcx| {
                                                this.open_snippet_form(window, dcx);
                                            }))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .child(create_icon(IconName::Plus, 12.0, primary_text))
                                                    .child(i18n("Add snippet")),
                                            ),
                                    ),
                            )
                            .child(
                                create_dialog_scroll_content("dlg-snippets-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .track_scroll(&self.scroll_handle)
                                    .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| cx.notify()))
                                    .gap(px(8.0))
                                    .when(snippets.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .w_full()
                                                .flex_1()
                                                .flex()
                                                .flex_col()
                                                .items_center()
                                                .justify_center()
                                                .gap(px(7.0))
                                                .py(px(24.0))
                                                .child(create_icon(IconName::Terminal, 26.0, muted))
                                                .child(
                                                    div()
                                                        .text_size(term_ui::ui_text_size(12.0))
                                                        .text_color(to_hsla(ui.ink))
                                                        .child(i18n("No snippets yet")),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(term_ui::ui_text_size(11.0))
                                                        .text_color(to_hsla(ui.muted))
                                                        .text_center()
                                                        .child(i18n("Add a command to reuse it in this profile.")),
                                                ),
                                        )
                                    })
                                    .children(snippets.into_iter().enumerate().map(|(i, snip)| {
                                        let cmd = snip.command.clone();
                                        let title = snip.title.clone();
                                        let title_for_run = title.clone();
                                        let id = snip.id.clone();
                                        let snippet_profile_id = snip.profile_id.clone();
                                        with_metro_tooltip(
                                            div()
                                                .id(("dlg-snip-card", i))
                                                .p(px(10.0))
                                                .bg(to_hsla(ui.control_bg))
                                                .border_1()
                                                .border_color(to_hsla(ui.line_soft))
                                                .hover(|s| s.border_color(to_hsla(ui.control_line)))
                                                .flex()
                                                .items_start()
                                                .gap(px(10.0))
                                                .child(
                                                    div()
                                                        .id(("dlg-snip-run", i))
                                                        .min_w_0()
                                                        .flex_1()
                                                        .cursor_pointer()
                                                        .flex()
                                                        .items_start()
                                                        .gap(px(10.0))
                                                        .on_click(cx.listener(move |this, _, window, dcx| {
                                                            let cmd_run = cmd.clone();
                                                            let title_run = title_for_run.clone();
                                                            let ran = this.workbench.update(dcx, |wb, wcx| {
                                                                let mut ran = false;
                                                                if let Some(tab) = wb.tabs.get(wb.active_tab_idx) {
                                                                    if tab.profile.id == snippet_profile_id {
                                                                        tab.primary_view.read(wcx).session.send_raw(format!("{cmd_run}\r").into_bytes());
                                                                        wb.status_message = i18n_args("Ran snippet: {title}", &[("title", &title_run)]);
                                                                        ran = true;
                                                                    }
                                                                }
                                                                wcx.notify();
                                                                ran
                                                            });
                                                            if ran {
                                                                this.close_self(window, dcx);
                                                            }
                                                        }))
                                                        // Leading run glyph in a fixed square so the
                                                        // title and command lines share one left edge
                                                        // and stay vertically centred together.
                                                        .child(
                                                            div()
                                                                .w(px(24.0))
                                                                .h(px(24.0))
                                                                .flex_shrink_0()
                                                                .bg(to_hsla(ui.control_hover))
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .child(create_icon(IconName::Play, 11.0, to_hsla(accent))),
                                                        )
                                                        .child(
                                                            div()
                                                                .min_w_0()
                                                                .flex_1()
                                                                .flex()
                                                                .flex_col()
                                                                .gap(px(2.0))
                                                                .child(
                                                                    div()
                                                                        .min_w_0()
                                                                        .overflow_hidden()
                                                                        .whitespace_nowrap()
                                                                        .text_size(term_ui::ui_text_size(12.0))
                                                                        .text_color(to_hsla(ui.ink))
                                                                        .child(title),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .overflow_hidden()
                                                                        .whitespace_nowrap()
                                                                        .text_size(term_ui::ui_text_size(11.0))
                                                                        .text_color(to_hsla(ui.muted))
                                                                        .child(snip.command),
                                                                ),
                                                        ),
                                                )
                                                .child(
                                                    create_icon_button(
                                                        ("snippet-delete", i),
                                                        IconName::Trash,
                                                        13.0,
                                                        24.0,
                                                        24.0,
                                                        to_hsla(ui.muted),
                                                        to_hsla(ui.active),
                                                        i18n("Delete snippet"),
                                                        &ui,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, dcx| {
                                                        this.workbench.update(dcx, |wb, wcx| {
                                                            wb.snippets.retain(|entry| entry.id != id);
                                                            wb.persist_workspaces(wcx);
                                                            wcx.notify();
                                                        });
                                                    })),
                                                ),
                                            i18n("Click to send this snippet to the current terminal"),
                                            &ui,
                                        )
                                    })),
                            ),
                    )
                    .child(self.render_dialog_scrollbar(&ui, cx)),
            )
            .child(
                create_dialog_footer(&ui).child(
                    create_dialog_secondary_button("snippets-close", &ui)
                        .on_click(cx.listener(|this, _, window, dcx| this.close_self(window, dcx)))
                        .child(i18n("Close")),
                ),
            )
            .when(form_open, |el| {
                el.child(self.render_snippet_form_overlay(
                    focus,
                    &ui,
                    &title_value,
                    &command_value,
                    add_enabled,
                    cx,
                ))
            })
    }

    /// Centered modal form laid over the snippets list for creating a snippet.
    fn render_snippet_form_overlay(
        &self,
        focus: CaretFocus,
        ui: &UiTokens,
        title_value: &str,
        command_value: &str,
        add_enabled: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let primary_text = to_hsla(term_ui::MetroDesignColors::from_ui(ui).primary_text);
        modal_backdrop("snippet-form-backdrop").child(
            modal_card(ui, 380.0)
                .child(create_dialog_embedded_titlebar(
                    ui,
                    i18n("Snippets"),
                    i18n("New snippet"),
                    div(),
                ))
                .child(
                    div()
                        .w_full()
                        .px(px(16.0))
                        .py(px(14.0))
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(
                            create_form_section()
                                .child(create_form_label(i18n("Name"), ui))
                                .child(self.session_text_field_with_placeholder(
                                    focus,
                                    "snippet-title",
                                    ActiveTextInput::SnippetTitle,
                                    title_value.to_owned(),
                                    i18n("e.g. Git status"),
                                    ui,
                                    cx,
                                )),
                        )
                        .child(
                            create_form_section()
                                .child(create_form_label(i18n("Command"), ui))
                                .child(self.session_text_field_with_placeholder(
                                    focus,
                                    "snippet-command",
                                    ActiveTextInput::SnippetCommand,
                                    command_value.to_owned(),
                                    i18n("e.g. git status --short"),
                                    ui,
                                    cx,
                                )),
                        )
                        .child(create_form_hint(
                            i18n("Runs in the current terminal for this profile."),
                            ui,
                        )),
                )
                .child(
                    create_dialog_footer(ui)
                        .child(
                            create_dialog_secondary_button("snippet-form-cancel", ui)
                                .on_click(cx.listener(|this, _, _, dcx| {
                                    this.close_snippet_form(dcx);
                                }))
                                .child(i18n("Cancel")),
                        )
                        .child(
                            create_dialog_primary_button("snippet-form-add", ui)
                                .when(!add_enabled, |button| button.opacity(0.5))
                                .on_click(cx.listener(|this, _, _, dcx| {
                                    this.submit_snippet_form(dcx);
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(create_icon(IconName::Plus, 12.0, primary_text))
                                        .child(i18n("Add snippet")),
                                ),
                        ),
                ),
        )
    }

    /// Open the add-snippet form, clearing any previous draft first.
    fn open_snippet_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_tab = {
            let wb = self.workbench.read(cx);
            wb.tabs.get(wb.active_tab_idx).is_some()
        };
        if !has_tab {
            return;
        }
        self.workbench.update(cx, |wb, wcx| {
            wb.snippet_draft_title.clear();
            wb.snippet_draft_command.clear();
            wb.active_input = ActiveTextInput::SnippetTitle;
            wb.edit_field = ActiveTextInput::None;
            wb.reset_caret();
            wcx.notify();
        });
        self.snippet_add_open = true;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Dismiss the add-snippet form and discard its draft.
    fn close_snippet_form(&mut self, cx: &mut Context<Self>) {
        self.snippet_add_open = false;
        self.workbench.update(cx, |wb, wcx| {
            wb.commit_number_edit(wcx);
            wb.snippet_draft_title.clear();
            wb.snippet_draft_command.clear();
            if matches!(
                wb.active_input,
                ActiveTextInput::SnippetTitle | ActiveTextInput::SnippetCommand
            ) {
                wb.active_input = ActiveTextInput::None;
            }
            wcx.notify();
        });
        cx.notify();
    }

    /// Validate and commit the draft shown in the add-snippet form.
    fn submit_snippet_form(&mut self, cx: &mut Context<Self>) {
        let added = self.workbench.update(cx, |wb, wcx| {
            let title = wb.snippet_draft_title.trim().to_owned();
            let command = wb.snippet_draft_command.trim().to_owned();
            let Some(profile) = wb
                .tabs
                .get(wb.active_tab_idx)
                .map(|tab| tab.profile.clone())
            else {
                return false;
            };
            if title.is_empty()
                || command.is_empty()
                || title.chars().any(char::is_control)
                || command.contains('\0')
            {
                return false;
            }
            let id = format!(
                "snippet-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos())
            );
            wb.snippets.push(SnippetEntry {
                id,
                profile_id: profile.id,
                title,
                category: profile.name,
                command,
            });
            wb.snippet_draft_title.clear();
            wb.snippet_draft_command.clear();
            wb.active_input = ActiveTextInput::None;
            wb.persist_workspaces(wcx);
            wcx.notify();
            true
        });
        if added {
            self.snippet_add_open = false;
            cx.notify();
        }
    }

    pub(in crate::shell) fn render_about_dialog_body(
        &self,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let settings = Workbench::persistence_path()
            .and_then(|path| {
                path.parent()
                    .map(|directory| directory.display().to_string())
            })
            .unwrap_or_else(|| i18n("Home directory unavailable").to_owned());
        let rows = [
            ("Version", env!("CARGO_PKG_VERSION").to_owned()),
            (
                "Backend",
                format!("Rust 2024 · MetroTerm {}", env!("CARGO_PKG_VERSION")),
            ),
            ("Runtime", i18n("Desktop app (GPUI 0.3.14)").to_owned()),
            ("Terminal", "alacritty_terminal 0.26.0".to_owned()),
            ("Settings", settings),
        ];
        let row_elements = rows
            .into_iter()
            .map(|(label, value)| {
                div()
                    .w_full()
                    .min_h(px(32.0))
                    .py(px(6.0))
                    .border_t_1()
                    .border_color(to_hsla(ui.line))
                    .flex()
                    .items_start()
                    .child(
                        div()
                            .w(px(105.0))
                            .flex_shrink_0()
                            .text_color(to_hsla(ui.muted))
                            .child(i18n(label)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_color(to_hsla(ui.ink))
                            .child(value),
                    )
            })
            .collect::<Vec<_>>();
        create_dialog_body()
            .child(create_dialog_content().child(
                create_dialog_padded_content()
                    .text_size(term_ui::ui_text_size(12.5))
                    .text_color(to_hsla(ui.ink))
                    .child(div().flex().items_baseline().gap(px(10.0))
                        .child(div().text_size(px(22.0)).child("MetroTerm"))
                        .child(div().text_size(term_ui::ui_text_size(12.0)).text_color(to_hsla(ui.muted)).child(env!("CARGO_PKG_VERSION"))))
                    .child(div().w_full().flex().flex_col().children(row_elements))
                    .child(div().w_full().border_1().border_color(to_hsla(ui.line)).bg(to_hsla(ui.bg))
                        .px(px(12.0)).py(px(10.0)).text_size(term_ui::ui_text_size(12.0)).text_color(to_hsla(ui.muted))
                        .child(i18n("A desktop terminal workbench for local shell, SSH, TCP, Telnet and serial sessions — Rust, GPUI and alacritty_terminal. Serial support is experimental.")))
            ))
            .child(create_dialog_footer(ui).child(create_dialog_primary_button("about-close", ui)
                .on_click(cx.listener(|this, _, window, dcx| this.close_self(window, dcx))).child(i18n("OK"))))
    }

    /// Explicit per-action consent for a bridged desktop write. Escape, the close button and
    /// expiry all deny; only the Allow button executes, and it revalidates before doing so.
    pub(in crate::shell) fn render_mcp_approval_body(
        &self,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let pending = self.workbench.read(cx).mcp.pending_write.as_ref();
        let label = |text: &'static str| create_form_label(i18n(text), ui);
        let hint = |text: String| create_form_hint(text, ui);
        let content = match pending {
            Some(pending) => create_dialog_content()
                .child(
                    create_dialog_padded_content()
                        .text_size(term_ui::ui_text_size(12.5))
                        .text_color(to_hsla(ui.ink))
                        .child(label("An external MCP client requests a desktop write action."))
                        .child(hint(i18n("Nothing happens unless you explicitly allow this exact action; the request times out and is refused otherwise.").to_owned()))
                        .child(hint(format!("{}: {}", i18n("Action"), pending.action())))
                        .child(hint(format!("{}: {}", i18n("Detail"), pending.summary())))
                        .child(hint(format!("{}: {}", i18n("Target"), pending.target_label())))
                        .child(hint(format!("{}: {}", i18n("Affected window"), pending.window_label())))
                        .child(hint(format!("{}: {}", i18n("Caller"), pending.caller_label())))
                        .child(hint(format!("{}: {}s", i18n("Auto-deny in"), pending.seconds_left()))),
                )
                .child(create_dialog_footer(ui)
                    .child(create_dialog_danger_button("mcp-approval-deny", ui)
                        .on_click(cx.listener(|this, _, _, dcx| {
                            this.mcp_deny_write_from_dialog(dcx);
                        }))
                        .child(i18n("Deny")))
                    .child(create_dialog_primary_button("mcp-approval-allow", ui)
                        .on_click(cx.listener(|this, _, _, dcx| {
                            this.mcp_allow_write_from_dialog(dcx);
                        }))
                        .child(i18n("Allow")))),
            None => create_dialog_content().child(
                create_dialog_padded_content()
                    .text_size(term_ui::ui_text_size(12.5))
                    .text_color(to_hsla(ui.ink))
                    .child(label("No pending MCP write request."))
                    .child(hint(i18n("The request was decided, revoked or expired. This window can be closed.").to_owned()))
                    .child(create_dialog_footer(ui).child(create_dialog_secondary_button("mcp-approval-close", ui)
                        .on_click(cx.listener(|this, _, window, dcx| this.close_self(window, dcx)))
                        .child(i18n("Close")))),
            ),
        };
        create_dialog_body().child(content)
    }
}

impl Workbench {
    /// Terminal sessions in the active workspace plus every suspended window.
    pub(in crate::shell) fn total_session_count(&self) -> usize {
        self.tabs.len()
            + self
                .windows
                .iter()
                .filter_map(|w| w.state.as_ref())
                .map(|w| w.tabs.len())
                .sum::<usize>()
    }

    /// Session count of one window; the active window uses live tabs.
    pub(in crate::shell) fn window_session_count(&self, idx: usize) -> usize {
        if idx == self.current_window {
            self.tabs.len()
        } else {
            self.windows
                .get(idx)
                .and_then(|w| w.state.as_ref())
                .map_or(0, |state| state.tabs.len())
        }
    }

    #[must_use]
    pub const fn modal_window_size(modal: ActiveModal) -> (f32, f32) {
        match modal {
            ActiveModal::CommandPalette => (500.0, 320.0),
            ActiveModal::FocusMode => (520.0, 720.0),
            ActiveModal::NewSession => (520.0, 540.0),
            ActiveModal::Settings => (520.0, 720.0),
            ActiveModal::LogSettings => (520.0, 540.0),
            ActiveModal::ProxySettings => (430.0, 405.0),
            ActiveModal::Tunnels => (480.0, 480.0),
            ActiveModal::Snippets => (520.0, 440.0),
            ActiveModal::About => (500.0, 480.0),
            ActiveModal::McpApproval => (520.0, 340.0),
            ActiveModal::JumpHost => (440.0, 400.0),
        }
    }

    pub(in crate::shell) fn render_window_dialog(
        &self,
        dialog: WindowDialog,
        focus: CaretFocus,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let idx = match dialog {
            WindowDialog::Rename(idx) | WindowDialog::RenameTab(idx) | WindowDialog::Close(idx) => {
                idx
            }
            WindowDialog::CloseTabs
            | WindowDialog::SignalProcess
            | WindowDialog::Exit
            | WindowDialog::ReplaceExport => self.current_window,
        };
        let name = self
            .windows
            .get(idx)
            .map(|w| w.name.clone())
            .unwrap_or_default();
        let count = self.window_session_count(idx);
        let rename = matches!(dialog, WindowDialog::Rename(_) | WindowDialog::RenameTab(_));
        let rename_tab = matches!(dialog, WindowDialog::RenameTab(_));
        let close_tabs = matches!(dialog, WindowDialog::CloseTabs);
        let replace_export = matches!(dialog, WindowDialog::ReplaceExport);
        let exit = matches!(dialog, WindowDialog::Exit);
        let signal_process = matches!(dialog, WindowDialog::SignalProcess);
        let total_count = self.total_session_count();
        let close_count = self.pending_close_tabs.len();
        modal_backdrop("window-dialog-backdrop")
            .child(
                modal_card(ui, 390.0)
                    .child(create_dialog_embedded_titlebar(
                        ui,
                        i18n(if close_tabs || rename_tab || replace_export {
                            "Terminal"
                        } else {
                            "Window"
                        }),
                        i18n(if signal_process {
                            "Confirm process signal"
                        } else if exit {
                            "Exit MetroTerm?"
                        } else if replace_export {
                            "Replace existing file?"
                        } else if close_tabs {
                            "Close terminal tabs"
                        } else if rename_tab {
                            "Rename terminal tab"
                        } else if rename {
                            "Rename workspace"
                        } else {
                            "Close window"
                        }),
                        div(),
                    ))
                    .child(
                        create_dialog_padded_content()
                            .child(div().text_size(term_ui::ui_text_size(12.0)).text_color(to_hsla(ui.ink)).child(
                                if signal_process {
                                    let pending = self.monitor_panel.read(&*cx).pending_signal();
                                    pending.map_or_else(String::new, |(target, signal)|
                                        i18n(if target.remote_lease.is_some() { "Send {signal} to remote SSH process {name} (PID {pid})?" } else { "Send {signal} to local process {name} (PID {pid})?" })
                                            .replace("{signal}", if signal == ProcessSignal::Kill { "SIGKILL" } else { "SIGTERM" })
                                            .replace("{name}", &target.name).replace("{pid}", &target.pid.to_string()))
                                } else if exit {
                                    i18n_args("Exit MetroTerm? {count} terminal session(s) across all workspaces will end.", &[("count", &total_count.to_string())])
                                } else if replace_export {
                                    i18n_args("Replace this file? Its current contents will be lost: {path}", &[("path", &self.pending_export.as_ref().map(|p| p.path.to_string_lossy().into_owned()).unwrap_or_default(),)])
                                } else if close_tabs {
                                    i18n_args("Close {count} terminal tab(s)? Their sessions will end.", &[("count", &close_count.to_string())])
                                } else if rename_tab {
                                    i18n("Enter a terminal tab title:").to_owned()
                                } else if rename {
                                    i18n("Enter a workspace name:").to_owned()
                                } else {
                                    i18n_args(
                                        "Close {name}? {count} terminal sessions will end.",
                                        &[("name", &name), ("count", &count.to_string())],
                                    )
                                },
                            ))
                            .when(rename, |el| {
                                el.child(
                                    create_form_field(
                                        div()
                                            .id("window-name-input")
                                            .relative()
                                            .h(px(26.0))
                                            .px(px(8.0)),
                                        ui,
                                        self.field_focused(focus, ActiveTextInput::WindowName),
                                    )
                                        .overflow_hidden()
                                        .flex()
                                        .items_center()
                                        .text_size(term_ui::ui_text_size(12.0))
                                        .text_color(to_hsla(ui.ink))
                                        .cursor_text()
                                        .child(ime::anchor(cx.entity(), self.focus_handle.clone()))
                                        .child(self.interactive_edit_value(
                                            ActiveTextInput::WindowName,
                                            self.window_name_draft.clone(),
                                            0,
                                            self.edit_value_view(
                                                focus,
                                                ActiveTextInput::WindowName,
                                                &self.window_name_draft,
                                                &self.window_name_draft,
                                            ),
                                            cx.entity(),
                                            self.focus_handle.clone(),
                                        )),
                                )
                            }),
                    )
                    .child(
                        create_dialog_footer(ui)
                            .child(
                                create_dialog_secondary_button("window-dialog-cancel", ui)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_window_dialog(window, cx);
                                    }))
                                    .child(i18n("Cancel")),
                            )
                            .child(
                                create_dialog_primary_button("window-dialog-confirm", ui)
                                    .child(i18n(if signal_process {
                                        "Send signal"
                                    } else if exit {
                                        "Exit"
                                    } else if replace_export {
                                        "Replace file"
                                    } else if rename {
                                        "Save"
                                    } else if close_tabs {
                                        "Close tabs"
                                    } else {
                                        "Close window"
                                    }))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit_window_dialog(window, cx)
                                    })),
                            ),
                    ),
            )
    }

    #[must_use]
    pub fn modal_title(modal: ActiveModal) -> &'static str {
        i18n(match modal {
            ActiveModal::CommandPalette => "Command palette (Ctrl+Shift+P)",
            ActiveModal::FocusMode => "Focus mode",
            ActiveModal::NewSession => "New connection",
            ActiveModal::Settings => "Settings",
            ActiveModal::LogSettings => "Log settings",
            ActiveModal::ProxySettings => "PROXY",
            ActiveModal::Tunnels => "SSH forwarding tunnels",
            ActiveModal::Snippets => "Command snippets",
            ActiveModal::About => "ABOUT",
            ActiveModal::McpApproval => "Desktop MCP approval",
            ActiveModal::JumpHost => "Custom jump host",
        })
    }

    #[must_use]
    pub fn resolve_dialog_window_bounds(
        parent_bounds: Option<Bounds<Pixels>>,
        dialog_w: f32,
        dialog_h: f32,
        cx: &App,
    ) -> Bounds<Pixels> {
        let dialog_size = size(px(dialog_w), px(dialog_h));
        if let Some(pb) = parent_bounds
            && pb.size.width > px(0.0)
            && pb.size.height > px(0.0)
        {
            let cx_pt = pb.center();
            let ox = (cx_pt.x - dialog_size.width * 0.5).max(px(0.0));
            let oy = (cx_pt.y - dialog_size.height * 0.5).max(px(0.0));
            Bounds::new(point(ox, oy), dialog_size)
        } else {
            Bounds::centered(None, dialog_size, cx)
        }
    }

    pub fn open_modal_window(&mut self, modal: ActiveModal, cx: &mut Context<Self>) {
        if self.lock_state.lock_view.is_some() {
            return;
        }
        // A native close confirmation owns the top of the stack. Do not overwrite it.
        if self.dialog_state.native_confirmation_open {
            self.activate_top_dialog(cx);
            return;
        }
        if self
            .dialog_state
            .dialog_window
            .is_some_and(|(active, _)| active == modal)
        {
            self.activate_top_dialog(cx);
            return;
        }
        dismiss_metro_tooltips(cx);
        self.commit_number_edit(cx);
        self.close_popovers();
        if let Some((old, handle)) = self.dialog_state.dialog_window.take() {
            self.dialog_state
                .suspended_dialogs
                .push((old, handle, self.active_input));
        }
        match modal {
            ActiveModal::CommandPalette => {
                self.active_input = ActiveTextInput::PaletteSearch;
                self.edit_field = ActiveTextInput::None;
                self.palette_query.clear();
            }
            ActiveModal::NewSession => {
                if self.draft_state.editing_profile_id.is_none()
                    && self.draft_state.draft_session_name.is_empty()
                {
                    self.draft_state.draft_session_name = i18n("New session").to_owned();
                }
                self.active_input = ActiveTextInput::NewSessionName;
                self.edit_field = ActiveTextInput::None;
            }
            ActiveModal::McpApproval => {
                self.active_input = ActiveTextInput::None;
                self.edit_field = ActiveTextInput::None;
            }
            ActiveModal::ProxySettings => {
                self.proxy_state.global_proxy_save_seq =
                    self.proxy_state.global_proxy_save_seq.wrapping_add(1);
                self.proxy_state.global_proxy_saving = false;
                self.proxy_state.proxy_test_password.zeroize();
                (
                    self.proxy_state.draft_proxy_kind,
                    self.proxy_state.draft_proxy_host,
                    self.proxy_state.draft_proxy_port,
                ) = match &self.proxy_state.global_proxy {
                    ProxySpec::None => (ProxyKind::None, String::new(), 1080),
                    ProxySpec::Socks5 { host, port } => (ProxyKind::Socks5, host.clone(), *port),
                    ProxySpec::HttpConnect { host, port } => {
                        (ProxyKind::HttpConnect, host.clone(), *port)
                    }
                };
                self.proxy_state.draft_proxy_username = self
                    .proxy_state
                    .global_proxy_username
                    .clone()
                    .unwrap_or_default();
                self.proxy_state.draft_proxy_remember_password =
                    self.proxy_state.global_proxy_credential_id.is_some();
                self.proxy_state.global_proxy_test_target = "www.gstatic.com/generate_204".into();
                self.active_input = ActiveTextInput::None;
                self.status_message.clear();
            }
            ActiveModal::LogSettings => {
                self.log_draft = self.logger.settings.clone();
                self.log_level_open = false;
                self.active_input = ActiveTextInput::None;
            }
            ActiveModal::Settings => {
                self.font_select_open = false;
                self.ui_font_select_open = false;
                self.preferences_draft = self.preferences_draft_from(true);
                self.active_input = ActiveTextInput::None;
            }
            ActiveModal::FocusMode
            | ActiveModal::Tunnels
            | ActiveModal::Snippets
            | ActiveModal::About => {
                self.active_input = ActiveTextInput::None;
            }
            ActiveModal::JumpHost => {
                self.active_input = ActiveTextInput::JumpHostUser;
                self.edit_field = ActiveTextInput::None;
            }
        }
        self.reset_caret();
        self.layout.active_modal = Some(modal);

        let parent_bounds = self.last_window_bounds;
        let native_titlebar = self.native_titlebar && cfg!(target_os = "linux");
        let title =
            if modal == ActiveModal::NewSession && self.draft_state.saving_as_profile.is_some() {
                i18n("Save Session As…")
            } else {
                Self::modal_title(modal)
            };
        let wb_entity = cx.entity();
        cx.defer(move |app_cx| {
            if wb_entity.read(app_cx).lock_state.lock_view.is_some()
                || wb_entity.read(app_cx).layout.active_modal != Some(modal)
            {
                return;
            }
            let (dw, dh) = Self::modal_window_size(modal);
            let mut dialog_bounds = Self::resolve_dialog_window_bounds(
                parent_bounds,
                dw + 2.0 * WINDOW_SHADOW_INSET,
                dh + 2.0 * WINDOW_SHADOW_INSET,
                app_cx,
            );
            if modal == ActiveModal::FocusMode
                && let Some(display) = app_cx.primary_display()
            {
                let area = display.visible_bounds();
                dialog_bounds.size.width = dialog_bounds.size.width.min(area.size.width);
                dialog_bounds.size.height = dialog_bounds.size.height.min(area.size.height);
                dialog_bounds.origin.x = dialog_bounds
                    .origin
                    .x
                    .max(area.origin.x)
                    .min(area.origin.x + area.size.width - dialog_bounds.size.width);
                dialog_bounds.origin.y = dialog_bounds
                    .origin
                    .y
                    .max(area.origin.y)
                    .min(area.origin.y + area.size.height - dialog_bounds.size.height);
            }
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(dialog_bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from(title)),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                window_decorations: Some(if native_titlebar {
                    WindowDecorations::Server
                } else {
                    WindowDecorations::Client
                }),
                window_background: WindowBackgroundAppearance::Transparent,
                window_min_size: Some(size(
                    px(360.0 + 2.0 * WINDOW_SHADOW_INSET),
                    px(180.0 + 2.0 * WINDOW_SHADOW_INSET),
                )),
                kind: WindowKind::Dialog,
                focus: true,
                show: true,
                is_movable: true,
                is_resizable: matches!(
                    modal,
                    ActiveModal::CommandPalette
                        | ActiveModal::ProxySettings
                        | ActiveModal::FocusMode
                        | ActiveModal::Settings
                        | ActiveModal::Tunnels
                        | ActiveModal::Snippets
                ),
                is_minimizable: false,
                app_id: Some("metroterm".to_owned()),
                ..Default::default()
            };

            let wb_for_view = wb_entity.clone();
            let weak_for_close = wb_entity.downgrade();
            if let Ok(handle) = app_cx.open_window(options, move |window, dcx| {
                let weak_cb = weak_for_close.clone();
                window.on_window_should_close(dcx, move |window, close_cx| {
                    weak_cb
                        .update(close_cx, |wb, wcx| {
                            let top = !wb.dialog_state.native_confirmation_open
                                && wb.dialog_state.dialog_window.as_ref().is_some_and(
                                    |(_, handle)| {
                                        window.window_handle().downcast::<MetroDialogWindow>()
                                            == Some(*handle)
                                    },
                                );
                            if top {
                                wb.on_dialog_closed(modal, wcx);
                                true
                            } else {
                                wb.activate_top_dialog(wcx);
                                false
                            }
                        })
                        .unwrap_or(true)
                });
                let view = dcx.new(|vcx| MetroDialogWindow::new(wb_for_view, modal, vcx));
                view.update(dcx, |dlg, vcx| {
                    let dialog_focus = dlg.focus_handle.clone();
                    vcx.on_blur(&dialog_focus, window, |dlg, _, cx| {
                        dlg.workbench.update(cx, |wb, wcx| {
                            if wb.layout.active_modal == Some(dlg.modal)
                                && wb.clear_stale_input(wcx)
                            {
                                wcx.notify();
                            }
                        });
                    })
                    .detach();
                    vcx.observe_window_activation(window, |dlg, window, cx| {
                        if window.is_window_active() && !dlg.is_top_dialog(window, cx) {
                            dlg.workbench
                                .update(cx, |wb, cx| wb.activate_top_dialog(cx));
                        }
                        if !window.is_window_active() {
                            dismiss_metro_tooltips(cx);
                            dlg.session_popup = None;
                            dlg.agent_sound_select_open = false;
                            dlg.terminal_colors_select_open = false;
                            dlg.tunnel_session_select_open = false;
                            dlg.auth_method_select_open = false;
                            dlg.proxy_kind_select_open = false;
                            dlg.jump_profile_select_open = false;
                            dlg.jump_auth_select_open = false;
                            let modal = dlg.modal;
                            dlg.workbench.update(cx, |wb, wcx| {
                                wb.font_select_open = false;
                                wb.ui_font_select_open = false;
                                wb.log_level_open = false;
                                if wb.layout.active_modal == Some(modal) {
                                    wb.clear_stale_input(wcx);
                                }
                                wcx.notify();
                            });
                            cx.notify();
                        }
                    })
                    .detach();
                    vcx.observe_window_bounds(window, |dlg, _, cx| {
                        dlg.session_popup = None;
                        dlg.agent_sound_select_open = false;
                        dlg.terminal_colors_select_open = false;
                        dlg.tunnel_session_select_open = false;
                        dlg.auth_method_select_open = false;
                        dlg.proxy_kind_select_open = false;
                        dlg.jump_profile_select_open = false;
                        dlg.jump_auth_select_open = false;
                        dlg.workbench.update(cx, |wb, wcx| {
                            wb.font_select_open = false;
                            wb.ui_font_select_open = false;
                            wb.log_level_open = false;
                            wcx.notify();
                        });
                        cx.notify();
                    })
                    .detach();
                });
                let fh = view.read(dcx).focus_handle.clone();
                window.focus(&fh, dcx);
                view
            }) {
                wb_entity.update(app_cx, |wb, wcx| {
                    wb.dialog_state.dialog_window = Some((modal, handle));
                    wcx.notify();
                });
            } else {
                wb_entity.update(app_cx, |wb, wcx| {
                    if wb.layout.active_modal == Some(modal) {
                        wb.on_dialog_closed(modal, wcx);
                        wb.status_message = "Unable to open dialog window.".into();
                        wcx.notify();
                    }
                });
            }
        });
        cx.notify();
    }

    pub(in crate::shell) fn activate_top_dialog(&mut self, cx: &mut Context<Self>) {
        if self.dialog_state.native_confirmation_open {
            if let Some(handle) = self.dialog_state.confirmation_window {
                cx.defer(move |app| {
                    let _ = handle.update(app, |dlg, window, cx| {
                        window.activate_window();
                        window.focus(&dlg.focus, cx);
                    });
                });
            }
        } else if let Some((_, handle)) = self.dialog_state.dialog_window {
            cx.defer(move |app| {
                let _ = handle.update(app, |dlg, window, cx| {
                    window.activate_window();
                    window.focus(&dlg.focus_handle, cx);
                });
            });
        }
    }

    fn restore_suspended_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some((modal, handle, input)) = self.dialog_state.suspended_dialogs.pop() {
            self.layout.active_modal = Some(modal);
            self.dialog_state.dialog_window = Some((modal, handle));
            self.active_input = input;
            self.reset_caret();
            self.activate_top_dialog(cx);
        } else {
            self.layout.active_modal = None;
            self.active_input = ActiveTextInput::None;
        }
        cx.notify();
    }

    pub fn close_modal_window(&mut self, cx: &mut Context<Self>) {
        let modal = self.layout.active_modal;
        let handle = self.dialog_state.dialog_window.map(|(_, handle)| handle);
        if let Some(modal) = modal {
            self.on_dialog_closed(modal, cx);
        }
        if let Some(handle) = handle {
            cx.defer(move |app| {
                let _ = handle.update(app, |_, window, _| window.remove_window());
            });
        }
    }

    pub fn toggle_modal_window(&mut self, modal: ActiveModal, cx: &mut Context<Self>) {
        if self.layout.active_modal == Some(modal) {
            self.close_modal_window(cx);
        } else {
            self.open_modal_window(modal, cx);
        }
    }

    pub(in crate::shell) fn on_dialog_closed(
        &mut self,
        modal: ActiveModal,
        cx: &mut Context<Self>,
    ) {
        if self.layout.active_modal != Some(modal) {
            return;
        }
        self.commit_number_edit(cx);
        // Clearing the active modal first avoids recursion when an MCP denial closes its UI.
        self.layout.active_modal = None;
        self.dialog_state.dialog_window = None;
        self.font_select_open = false;
        self.ui_font_select_open = false;
        if modal == ActiveModal::McpApproval {
            self.mcp_deny_pending_write(cx);
        }
        if modal == ActiveModal::Tunnels {
            self.cancel_tunnel_edit(cx);
        }
        if modal == ActiveModal::JumpHost {
            // The hop form is transient: drop the edit target and any typed
            // secret so reopening always starts from a clean, add-mode form.
            self.clear_jump_form();
            if self.active_input == ActiveTextInput::JumpHostPassword
                || matches!(
                    self.active_input,
                    ActiveTextInput::JumpHostUser
                        | ActiveTextInput::JumpHostHost
                        | ActiveTextInput::JumpHostPort
                        | ActiveTextInput::JumpHostIdentityFile
                )
            {
                self.active_input = ActiveTextInput::None;
                self.edit_field = ActiveTextInput::None;
            }
        }
        if matches!(modal, ActiveModal::NewSession | ActiveModal::ProxySettings) {
            self.reset_session_draft();
            self.draft_state.editing_profile_id = None;
            self.draft_state.saving_as_profile = None;
            self.draft_state.editing_defaults = false;
            self.draft_state.draft_parent_folder = None;
        }
        self.restore_suspended_dialog(cx);
    }
}
