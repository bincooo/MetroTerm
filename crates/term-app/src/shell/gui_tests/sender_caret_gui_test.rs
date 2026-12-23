//! X11 regression: the Sender editor and number-field carets are driven by the
//! single global 530ms tick, reset on activity and hide when the panel loses
//! focus.
use super::*;
use gpui::{InputEvent, MouseUpEvent};
use term_sender::{ActiveField, NumberField};

struct SenderCaretProbe {
    workbench: Entity<Workbench>,
    blur_focus: FocusHandle,
}

impl Render for SenderCaretProbe {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self.workbench.read(cx).sender_panel.clone();
        let blur_focus = self.blur_focus.clone();
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().w_full().child(panel))
            .child(
                div()
                    .id("sender-caret-blur-target")
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w(px(120.0))
                    .h(px(30.0))
                    .track_focus(&blur_focus)
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        window.focus(&blur_focus, cx);
                    }),
            )
    }
}

fn click(window: &mut Window, cx: &mut App, position: gpui::Point<gpui::Pixels>) {
    window.dispatch_event(
        MouseDownEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..Default::default()
        }
        .to_platform_input(),
        cx,
    );
    window.dispatch_event(
        MouseUpEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..Default::default()
        }
        .to_platform_input(),
        cx,
    );
}

fn key(window: &mut Window, cx: &mut App, name: &'static str) {
    let mut keystroke = gpui::Keystroke::parse(name).unwrap();
    if name.len() == 1 {
        keystroke.key_char = Some(name.into());
    }
    window.dispatch_event(
        KeyDownEvent {
            keystroke,
            is_held: false,
            prefer_character_input: false,
        }
        .to_platform_input(),
        cx,
    );
}

/// The caret is painted only while the field is active, the panel holds window
/// focus, the window is OS-active, the selection is collapsed and the blink
/// phase is visible — the same predicate the renderer uses.
fn caret_painted(wb: &Workbench, cx: &App, window: &Window, field: ActiveField) -> bool {
    let panel = wb.sender_panel.read(cx);
    let selection = match field {
        ActiveField::Editor => {
            let text = panel.state().buffer.clone();
            let (anchor, cursor) = panel.edit_selection(&text);
            (anchor != cursor).then_some((anchor.min(cursor), anchor.max(cursor)))
        }
        ActiveField::Number(number) => panel.number_selection(number),
        ActiveField::None => None,
    };
    panel.caret_paintable(
        field,
        panel.focus_handle().is_focused(window),
        window.is_window_active(),
        selection,
    )
}

#[derive(Default)]
struct SenderCaretState {
    phase: u8,
    typed: String,
    selection: (usize, usize),
}

#[test]
#[ignore = "requires isolated X11 and a window manager"]
fn sender_editor_caret_blinks_resets_on_activity_and_hides_on_blur() {
    run_gui_phases(
        160,
        Duration::from_millis(100),
        crate::actions::register_keybindings,
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(40.0), px(40.0)),
                size(px(400.0), px(400.0)),
            ))),
            show: true,
            ..Default::default()
        },
        |window, cx| {
            let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
            wb.update(cx, |wb, cx| {
                wb.sender_panel.update(cx, |panel, _| {
                    panel.state_mut().buffer = "abc".into();
                    panel.state_mut().cursor = 3;
                });
                wb.observe_popup_parent(window, cx);
                wb.observe_panel_focus(window, cx);
            });
            let blur_focus = cx.focus_handle();
            cx.new(|cx| {
                cx.observe(&wb, |_, _, cx| cx.notify()).detach();
                SenderCaretProbe {
                    workbench: wb,
                    blur_focus,
                }
            })
        },
        SenderCaretState::default(),
        "timed out waiting for sender editor caret GUI phases".to_owned(),
        None,
        move |state, app, handle| {
            let wb = handle
                .read_with(app, |probe, _| probe.workbench.clone())
                .map_err(|e| e.to_string())?;
            app.update_window(handle.into(), |_, window, cx| -> Result<bool, String> {
                match state.phase {
                    0 => {
                        // Focusing the editor (an activity event) must surface
                        // the caret immediately, not one blink late.
                        let focus = wb.read(cx).sender_panel.read(cx).focus_handle();
                        window.focus(&focus, cx);
                        wb.update(cx, |wb, cx| {
                            wb.sender_panel
                                .update(cx, |panel, pcx| panel.activate_editor(pcx));
                        });
                        let panel = wb.read(cx).sender_panel.read(cx);
                        if panel.active_field() != ActiveField::Editor {
                            return Err(format!(
                                "editor was not focused on activation: {:?}",
                                panel.active_field()
                            ));
                        }
                        if !caret_painted(wb.read(cx), cx, window, ActiveField::Editor) {
                            return Err("focused editor caret was not visible immediately".into());
                        }
                        state.phase = 1;
                        Ok(false)
                    }
                    1 => {
                        // The single global 530ms tick must flip the caret off.
                        if caret_painted(wb.read(cx), cx, window, ActiveField::Editor) {
                            return Ok(false);
                        }
                        state.phase = 2;
                        Ok(false)
                    }
                    2 => {
                        // Typing while the caret is hidden surfaces it again.
                        key(window, cx, "x");
                        let text = wb.read(cx).sender_panel.read(cx).state().buffer.clone();
                        if text != "abcx" {
                            return Err(format!("typing did not edit the editor: {text:?}"));
                        }
                        if !caret_painted(wb.read(cx), cx, window, ActiveField::Editor) {
                            return Err("activity did not reset the editor caret to visible".into());
                        }
                        state.typed = text;
                        state.phase = 3;
                        Ok(false)
                    }
                    3 => {
                        // A non-empty selection suppresses the caret.
                        key(window, cx, "shift-left");
                        let panel = wb.read(cx).sender_panel.read(cx);
                        let (anchor, cursor) = panel.edit_selection(&panel.state().buffer);
                        if anchor == cursor {
                            return Err("shift-left did not create a selection".into());
                        }
                        if caret_painted(wb.read(cx), cx, window, ActiveField::Editor) {
                            return Err("open editor selection still painted a caret".into());
                        }
                        state.selection = (anchor, cursor);
                        state.phase = 4;
                        Ok(false)
                    }
                    4 => {
                        // Collapsing the selection restores the caret.
                        key(window, cx, "left");
                        let panel = wb.read(cx).sender_panel.read(cx);
                        let (anchor, cursor) = panel.edit_selection(&panel.state().buffer);
                        if anchor != cursor {
                            return Err("left did not collapse the editor selection".into());
                        }
                        if !caret_painted(wb.read(cx), cx, window, ActiveField::Editor) {
                            return Err(
                                "collapsed editor selection did not restore the caret".into()
                            );
                        }
                        state.phase = 5;
                        Ok(false)
                    }
                    5 => {
                        // Select again so blur has selection data to preserve.
                        key(window, cx, "shift-left");
                        let panel = wb.read(cx).sender_panel.read(cx);
                        let (anchor, cursor) = panel.edit_selection(&panel.state().buffer);
                        if anchor == cursor {
                            return Err("shift-left did not recreate a selection".into());
                        }
                        state.selection = (anchor, cursor);
                        state.phase = 6;
                        Ok(false)
                    }
                    6 => {
                        // Clicking another control blurs the panel and clears
                        // its stale active field.
                        click(window, cx, point(px(40.0), px(385.0)));
                        state.phase = 7;
                        Ok(false)
                    }
                    _ => {
                        let panel = wb.read(cx).sender_panel.read(cx);
                        if panel.active_field() != ActiveField::None {
                            return Err(format!(
                                "blur left stale sender active field: {:?}",
                                panel.active_field()
                            ));
                        }
                        if caret_painted(wb.read(cx), cx, window, ActiveField::Editor) {
                            return Err("blurred editor still paints a caret".into());
                        }
                        if panel.state().buffer != state.typed {
                            return Err("blur lost the editor text".into());
                        }
                        let preserved = panel.edit_selection(&state.typed);
                        if preserved != state.selection {
                            return Err(format!(
                                "blur lost editor selection data: {preserved:?} != {:?}",
                                state.selection
                            ));
                        }
                        Ok(true)
                    }
                }
            })
            .map_err(|e| e.to_string())?
        },
        None,
    )
    .expect("sender editor caret GUI test failed");
}

#[test]
#[ignore = "requires isolated X11 and a window manager"]
fn sender_number_caret_blinks_resets_on_activity_and_hides_on_blur() {
    run_gui_phases(
        160,
        Duration::from_millis(100),
        crate::actions::register_keybindings,
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(40.0), px(40.0)),
                size(px(400.0), px(400.0)),
            ))),
            show: true,
            ..Default::default()
        },
        |window, cx| {
            let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
            wb.update(cx, |wb, cx| {
                wb.observe_popup_parent(window, cx);
                wb.observe_panel_focus(window, cx);
            });
            let blur_focus = cx.focus_handle();
            cx.new(|cx| {
                cx.observe(&wb, |_, _, cx| cx.notify()).detach();
                SenderCaretProbe {
                    workbench: wb,
                    blur_focus,
                }
            })
        },
        SenderCaretState::default(),
        "timed out waiting for sender number caret GUI phases".to_owned(),
        None,
        move |state, app, handle| {
            let wb = handle
                .read_with(app, |probe, _| probe.workbench.clone())
                .map_err(|e| e.to_string())?;
            app.update_window(handle.into(), |_, window, cx| -> Result<bool, String> {
                let field = ActiveField::Number(NumberField::Count);
                match state.phase {
                    0 => {
                        // Focusing the number field surfaces its caret at once.
                        let focus = wb.read(cx).sender_panel.read(cx).focus_handle();
                        window.focus(&focus, cx);
                        wb.update(cx, |wb, cx| {
                            wb.sender_panel.update(cx, |panel, pcx| {
                                panel.start_number_edit(NumberField::Count, pcx);
                                pcx.notify();
                            });
                        });
                        let panel = wb.read(cx).sender_panel.read(cx);
                        if panel.active_field() != field {
                            return Err(format!(
                                "count field was not focused on activation: {:?}",
                                panel.active_field()
                            ));
                        }
                        if !caret_painted(wb.read(cx), cx, window, field) {
                            return Err("focused number caret was not visible immediately".into());
                        }
                        state.phase = 1;
                        Ok(false)
                    }
                    1 => {
                        // The single global 530ms tick must flip the caret off.
                        if caret_painted(wb.read(cx), cx, window, field) {
                            return Ok(false);
                        }
                        state.phase = 2;
                        Ok(false)
                    }
                    2 => {
                        // Typing while hidden surfaces the number caret again.
                        key(window, cx, "2");
                        if !caret_painted(wb.read(cx), cx, window, field) {
                            return Err("activity did not reset the number caret to visible".into());
                        }
                        state.phase = 3;
                        Ok(false)
                    }
                    3 => {
                        // A non-empty selection suppresses the caret.
                        key(window, cx, "shift-left");
                        let selection = wb
                            .read(cx)
                            .sender_panel
                            .read(cx)
                            .number_selection(NumberField::Count);
                        let Some(selection) = selection else {
                            return Err("shift-left did not create a number selection".into());
                        };
                        if caret_painted(wb.read(cx), cx, window, field) {
                            return Err("open number selection still painted a caret".into());
                        }
                        state.selection = selection;
                        state.phase = 4;
                        Ok(false)
                    }
                    4 => {
                        // Collapsing the selection restores the caret.
                        key(window, cx, "left");
                        if wb
                            .read(cx)
                            .sender_panel
                            .read(cx)
                            .number_selection(NumberField::Count)
                            .is_some()
                        {
                            return Err("left did not collapse the number selection".into());
                        }
                        if !caret_painted(wb.read(cx), cx, window, field) {
                            return Err(
                                "collapsed number selection did not restore the caret".into()
                            );
                        }
                        state.phase = 5;
                        Ok(false)
                    }
                    5 => {
                        // Select again so blur has selection data to preserve.
                        key(window, cx, "shift-end");
                        let selection = wb
                            .read(cx)
                            .sender_panel
                            .read(cx)
                            .number_selection(NumberField::Count);
                        let Some(selection) = selection else {
                            return Err("shift-end did not recreate a number selection".into());
                        };
                        state.selection = selection;
                        state.phase = 6;
                        Ok(false)
                    }
                    6 => {
                        // Clicking another control blurs the panel and clears
                        // its stale active field.
                        click(window, cx, point(px(40.0), px(385.0)));
                        state.phase = 7;
                        Ok(false)
                    }
                    _ => {
                        let panel = wb.read(cx).sender_panel.read(cx);
                        if panel.active_field() != ActiveField::None {
                            return Err(format!(
                                "blur left stale sender active field: {:?}",
                                panel.active_field()
                            ));
                        }
                        if caret_painted(wb.read(cx), cx, window, field) {
                            return Err("blurred number field still paints a caret".into());
                        }
                        let preserved = panel.number_selection(NumberField::Count);
                        if preserved != Some(state.selection) {
                            return Err(format!(
                                "blur lost number selection data: {preserved:?} != {:?}",
                                Some(state.selection)
                            ));
                        }
                        Ok(true)
                    }
                }
            })
            .map_err(|e| e.to_string())?
        },
        None,
    )
    .expect("sender number caret GUI test failed");
}
