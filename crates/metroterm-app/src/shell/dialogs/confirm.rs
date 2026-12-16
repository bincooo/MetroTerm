use super::*;

pub(in crate::shell) struct NativeCloseConfirmation {
    workbench: WeakEntity<Workbench>,
    parent: WindowHandle<Workbench>,
    dialog: WindowDialog,
    generation: u64,
    pub(in crate::shell) focus: FocusHandle,
}

impl NativeCloseConfirmation {
    fn finish(&self, confirm: bool, window: &mut Window, cx: &mut Context<Self>) {
        let parent = self.parent;
        let expected = self.dialog;
        let generation = self.generation;
        window.remove_window();
        cx.defer(move |app| {
            let _ = parent.update(app, |wb, main, cx| {
                if wb.window_dialog == Some(expected) && wb.confirmation_generation == generation {
                    if confirm {
                        wb.submit_window_dialog(main, cx);
                    } else {
                        wb.cancel_window_dialog(main, cx);
                    }
                }
            });
        });
    }
}

impl Render for NativeCloseConfirmation {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(wb) = self.workbench.upgrade() else {
            window.remove_window();
            return div().into_any_element();
        };
        let state = wb.read(cx);
        if state.window_dialog != Some(self.dialog)
            || state.confirmation_generation != self.generation
            || !state.native_confirmation_open
        {
            window.remove_window();
            return div().into_any_element();
        }
        let ui = state.theme.ui;
        let (title, message, action) = match self.dialog {
            WindowDialog::CloseTabs => (
                tr("Close terminal tabs"),
                tr("Close {count} terminal tab(s)? Their sessions will end.")
                    .replace("{count}", &state.pending_close_tabs.len().to_string()),
                tr("Close tabs"),
            ),
            WindowDialog::Exit => {
                let n = state.total_session_count();
                (tr("Exit MetroTerm?"), tr("Exit MetroTerm? {count} terminal session(s) across all workspaces will end.").replace("{count}", &n.to_string()), tr("Exit"))
            }
            WindowDialog::Close(index) => {
                let name = state
                    .windows
                    .get(index)
                    .map(|w| w.name.as_str())
                    .unwrap_or("");
                let count = state.window_session_count(index);
                let msg = if state.language == Language::English {
                    format!("Close {name}? {count} terminal session(s) will end.")
                } else {
                    format!("关闭 {name}？其中 {count} 个终端会话将结束。")
                };
                (tr("Close window"), msg, tr("Close window"))
            }
            _ => {
                window.remove_window();
                return div().into_any_element();
            }
        };
        div()
            .id("native-close-confirmation")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .font_family(Workbench::ui_font_family(window))
            .text_color(to_hsla(ui.ink))
            .bg(to_hsla(ui.menu_bg))
            .border_1()
            .border_color(to_hsla(ui.window_border))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => this.finish(false, window, cx),
                    "enter" | "return" => this.finish(true, window, cx),
                    _ => {}
                }
            }))
            .child(create_dialog_titlebar(
                &ui,
                to_hsla(ui.ink),
                tr("Window"),
                title,
                div(),
            ))
            .child(
                create_dialog_padded_content().flex_1().child(
                    div()
                        .text_size(metroterm_ui::ui_text_size(12.0))
                        .child(message),
                ),
            )
            .child(
                create_dialog_footer(&ui)
                    .child(
                        create_dialog_secondary_button("native-confirm-cancel", &ui)
                            .child(tr("Cancel"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.finish(false, window, cx)),
                            ),
                    )
                    .child(
                        create_dialog_primary_button("native-confirm-submit", &ui)
                            .child(action)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.finish(true, window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Workbench {
    pub(in crate::shell) fn open_native_confirmation(
        &mut self,
        dialog: WindowDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(parent) = window.window_handle().downcast::<Workbench>() else {
            return;
        };
        let bounds = window.bounds();
        let wb = cx.entity();
        let native = self.native_titlebar && cfg!(target_os = "linux");
        let generation = self.confirmation_generation;
        cx.defer(move |app| {
            if wb.read(app).window_dialog != Some(dialog)
                || wb.read(app).confirmation_generation != generation
            {
                return;
            }
            let size = size(px(390.0), px(160.0));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    bounds.center() - point(size.width * 0.5, size.height * 0.5),
                    size,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from(tr("Confirm"))),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                window_decorations: Some(if native {
                    WindowDecorations::Server
                } else {
                    WindowDecorations::Client
                }),
                kind: WindowKind::Dialog,
                focus: true,
                show: true,
                is_movable: true,
                is_resizable: false,
                is_minimizable: false,
                app_id: Some("metroterm-gpui".to_owned()),
                ..Default::default()
            };
            // The root may render during open_window, so publish the modal state first.
            wb.update(app, |wb, cx| {
                wb.native_confirmation_open = true;
                cx.notify();
            });
            let weak = wb.downgrade();
            let result = app.open_window(options, move |window, cx| {
                window.on_window_should_close(cx, move |_, app| {
                    let _ = parent.update(app, |wb, main, cx| {
                        if wb.window_dialog == Some(dialog)
                            && wb.confirmation_generation == generation
                        {
                            wb.cancel_window_dialog(main, cx);
                        }
                    });
                    true
                });
                let entity = cx.new(|cx| NativeCloseConfirmation {
                    workbench: weak,
                    parent,
                    dialog,
                    generation,
                    focus: cx.focus_handle(),
                });
                entity.update(cx, |this, cx| {
                    if let Some(wb) = this.workbench.upgrade() {
                        cx.observe(&wb, |_, _, cx| cx.notify()).detach();
                    }
                    window.focus(&this.focus, cx);
                });
                entity
            });
            match result {
                Ok(handle) => wb.update(app, |wb, cx| {
                    if wb.confirmation_generation == generation {
                        wb.confirmation_window = Some(handle);
                        cx.notify();
                    }
                }),
                Err(_) => wb.update(app, |wb, cx| {
                    if wb.window_dialog == Some(dialog) && wb.confirmation_generation == generation
                    {
                        wb.native_confirmation_open = false;
                        cx.notify();
                    }
                }),
            }
        });
    }
}
