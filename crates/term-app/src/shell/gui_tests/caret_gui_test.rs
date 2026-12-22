//! X11 regression: dialog input caret blinks, resets on activity and hides on blur.
use super::*;
use gpui::{InputEvent, MouseUpEvent};

struct CaretProbe {
    workbench: Entity<Workbench>,
    focus: FocusHandle,
    blur_focus: FocusHandle,
}

impl Render for CaretProbe {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wb = self.workbench.read(cx);
        let field = ActiveTextInput::NewSessionName;
        let text = wb.draft_state.draft_session_name.clone();
        let focus = CaretFocus::new(&self.focus, window);
        let content = wb.edit_value_view(focus, field, &text, &text);
        let input = wb.interactive_edit_value(
            field,
            text.clone(),
            0,
            content,
            self.workbench.clone(),
            self.focus.clone(),
        );
        let blur_focus = self.blur_focus.clone();
        div()
            .track_focus(&self.focus)
            .on_key_down({
                let entity = self.workbench.clone();
                move |event: &KeyDownEvent, _, cx| {
                    entity.update(cx, |wb, cx| wb.edit_field_key(&event.keystroke, cx));
                }
            })
            .p(px(20.0))
            .child(
                create_form_text_input("caret-probe-input", &wb.theme.ui, wb.active_input == field)
                    .w(px(160.0))
                    .child(input),
            )
            .child(
                div()
                    .id("caret-blur-target")
                    .mt(px(20.0))
                    .w(px(160.0))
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
    if name == "x" {
        keystroke.key_char = Some("x".into());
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

fn caret_painted(
    wb: &Workbench,
    focus: &FocusHandle,
    window: &Window,
    field: ActiveTextInput,
) -> bool {
    let (anchor, cursor) = wb.edit_selection(field, &wb.draft_state.draft_session_name);
    let selection = (anchor != cursor).then_some((anchor.min(cursor), anchor.max(cursor)));
    wb.caret_paintable(CaretFocus::new(focus, window), field, selection)
}

#[derive(Default)]
struct CaretState {
    phase: u8,
    typed: String,
    selection: (usize, usize),
}

#[test]
#[ignore = "requires isolated X11 and a window manager"]
fn dialog_input_caret_blinks_resets_on_activity_and_hides_on_blur() {
    run_gui_phases(
        150,
        Duration::from_millis(100),
        crate::actions::register_keybindings,
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(40.0), px(40.0)),
                size(px(400.0), px(240.0)),
            ))),
            show: true,
            ..Default::default()
        },
        |window, cx| {
            let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
            wb.update(cx, |wb, _| {
                wb.draft_state.draft_session_name = "abc".into();
            });
            let focus = wb.read(cx).focus_handle.clone();
            wb.update(cx, |wb, cx| wb.observe_popup_parent(window, cx));
            let blur_focus = cx.focus_handle();
            window.focus(&focus, cx);
            cx.new(|cx| {
                cx.observe(&wb, |_, _, cx| cx.notify()).detach();
                CaretProbe {
                    workbench: wb,
                    focus,
                    blur_focus,
                }
            })
        },
        CaretState::default(),
        "timed out waiting for caret GUI phases".to_owned(),
        None,
        move |state, app, handle| {
            let wb = handle
                .read_with(app, |probe, _| probe.workbench.clone())
                .map_err(|e| e.to_string())?;
            let focus = handle
                .read_with(app, |probe, _| probe.focus.clone())
                .map_err(|e| e.to_string())?;
            let field = ActiveTextInput::NewSessionName;
            app.update_window(handle.into(), |_, window, cx| -> Result<bool, String> {
                match state.phase {
                    0 => {
                        click(window, cx, point(px(160.0), px(32.0)));
                        let wb = wb.read(cx);
                        if wb.active_input != field {
                            return Err("click did not focus the dialog input".into());
                        }
                        if !caret_painted(wb, &focus, window, field) {
                            return Err("focused input caret was not visible immediately".into());
                        }
                        state.phase = 1;
                        Ok(false)
                    }
                    1 => {
                        // The global 530ms tick must flip the focused caret off.
                        if caret_painted(wb.read(cx), &focus, window, field) {
                            return Ok(false);
                        }
                        state.phase = 2;
                        Ok(false)
                    }
                    2 => {
                        // Typing while the caret is hidden must surface it again.
                        key(window, cx, "x");
                        let wb = wb.read(cx);
                        let text = wb.draft_state.draft_session_name.clone();
                        if text != "abcx" {
                            return Err(format!("typing did not edit the input: {text:?}"));
                        }
                        if !caret_painted(wb, &focus, window, field) {
                            return Err("activity did not reset the caret to visible".into());
                        }
                        state.typed = text;
                        state.phase = 3;
                        Ok(false)
                    }
                    3 => {
                        // A non-empty selection suppresses the caret even while visible.
                        key(window, cx, "shift-left");
                        let wb = wb.read(cx);
                        let selection =
                            wb.edit_selection(field, &wb.draft_state.draft_session_name);
                        if selection.0 == selection.1 {
                            return Err("shift-left did not create a selection".into());
                        }
                        if caret_painted(wb, &focus, window, field) {
                            return Err("open selection still painted a caret".into());
                        }
                        state.selection = selection;
                        state.phase = 4;
                        Ok(false)
                    }
                    4 => {
                        // Collapsing the selection restores the caret.
                        key(window, cx, "left");
                        let wb = wb.read(cx);
                        let selection =
                            wb.edit_selection(field, &wb.draft_state.draft_session_name);
                        if selection.0 != selection.1 {
                            return Err("left did not collapse the selection".into());
                        }
                        if !caret_painted(wb, &focus, window, field) {
                            return Err("collapsed selection did not restore the caret".into());
                        }
                        state.phase = 5;
                        Ok(false)
                    }
                    5 => {
                        // Select again so blur has selection data to preserve.
                        key(window, cx, "shift-left");
                        let wb = wb.read(cx);
                        let selection =
                            wb.edit_selection(field, &wb.draft_state.draft_session_name);
                        if selection.0 == selection.1 {
                            return Err("shift-left did not recreate a selection".into());
                        }
                        state.selection = selection;
                        state.phase = 6;
                        Ok(false)
                    }
                    6 => {
                        // Clicking another control blurs the input and clears its caret.
                        click(window, cx, point(px(50.0), px(82.0)));
                        state.phase = 7;
                        Ok(false)
                    }
                    _ => {
                        let wb = wb.read(cx);
                        if wb.active_input != ActiveTextInput::None {
                            return Err(format!(
                                "blur left stale active input: {:?}",
                                wb.active_input
                            ));
                        }
                        if caret_painted(wb, &focus, window, field) {
                            return Err("blurred input still paints a caret".into());
                        }
                        if wb.draft_state.draft_session_name != state.typed {
                            return Err("blur lost the input text".into());
                        }
                        let selection = (wb.edit_anchor, wb.edit_cursor);
                        if selection != state.selection {
                            return Err(format!(
                                "blur lost selection data: {selection:?} != {:?}",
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
    .expect("caret GUI test failed");
}
