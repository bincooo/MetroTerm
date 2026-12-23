//! X11 regression: the Filer search caret is driven by the single global
//! 530ms tick, resets on activity and hides when the panel loses focus.
use super::*;
use gpui::{InputEvent, MouseUpEvent};
use term_files::{FilerAction, FilesField};

struct FilesCaretProbe {
    workbench: Entity<Workbench>,
    blur_focus: FocusHandle,
}

impl Render for FilesCaretProbe {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self.workbench.read(cx).files_panel.clone();
        let blur_focus = self.blur_focus.clone();
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().w_full().child(panel))
            .child(
                div()
                    .id("files-caret-blur-target")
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

/// The search caret is painted only while the field is active, the panel holds
/// window focus, the window is OS-active, the selection is collapsed and the
/// blink phase is visible — the same predicate the renderer uses.
fn caret_painted(wb: &Workbench, cx: &App, window: &Window) -> bool {
    let panel = wb.files_panel.read(cx);
    let text = panel.state().filer.search_query.clone();
    let (anchor, cursor) = panel.edit_selection(&text);
    let selection = (anchor != cursor).then(|| (anchor.min(cursor), anchor.max(cursor)));
    let panel_focused = panel.focus_handle().is_focused(window);
    panel.caret_paintable(
        FilesField::Search,
        panel_focused,
        window.is_window_active(),
        selection,
    )
}

#[derive(Default)]
struct FilesCaretState {
    phase: u8,
    typed: String,
    selection: (usize, usize),
}

#[test]
#[ignore = "requires isolated X11 and a window manager"]
fn files_search_caret_blinks_resets_on_activity_and_hides_on_blur() {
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
                wb.files_panel.update(cx, |panel, _| {
                    panel.state_mut().filer.search_open = true;
                    panel.state_mut().filer.search_query = "abc".into();
                });
            });
            wb.update(cx, |wb, cx| {
                wb.observe_popup_parent(window, cx);
                wb.observe_panel_focus(window, cx);
            });
            let blur_focus = cx.focus_handle();
            cx.new(|cx| {
                cx.observe(&wb, |_, _, cx| cx.notify()).detach();
                FilesCaretProbe {
                    workbench: wb,
                    blur_focus,
                }
            })
        },
        FilesCaretState::default(),
        "timed out waiting for files caret GUI phases".to_owned(),
        None,
        move |state, app, handle| {
            let wb = handle
                .read_with(app, |probe, _| probe.workbench.clone())
                .map_err(|e| e.to_string())?;
            app.update_window(handle.into(), |_, window, cx| -> Result<bool, String> {
                match state.phase {
                    0 => {
                        // Focusing the search input (an activity event) must
                        // surface the caret immediately, not one blink late.
                        let focus = wb.read(cx).files_panel.read(cx).focus_handle();
                        window.focus(&focus, cx);
                        wb.update(cx, |wb, cx| {
                            wb.files_panel.update(cx, |panel, cx| {
                                panel.apply_filer_action(FilerAction::FocusSearch, cx);
                            });
                        });
                        let panel = wb.read(cx).files_panel.read(cx);
                        if panel.active_field() != FilesField::Search {
                            return Err(format!(
                                "search was not focused on activation: {:?}",
                                panel.active_field()
                            ));
                        }
                        if !caret_painted(wb.read(cx), cx, window) {
                            return Err("focused search caret was not visible immediately".into());
                        }
                        state.phase = 1;
                        Ok(false)
                    }
                    1 => {
                        // The single global 530ms tick must flip the caret off.
                        if caret_painted(wb.read(cx), cx, window) {
                            return Ok(false);
                        }
                        state.phase = 2;
                        Ok(false)
                    }
                    2 => {
                        // Typing while the caret is hidden surfaces it again.
                        key(window, cx, "x");
                        let text = wb
                            .read(cx)
                            .files_panel
                            .read(cx)
                            .state()
                            .filer
                            .search_query
                            .clone();
                        if text != "abcx" {
                            return Err(format!("typing did not edit the search: {text:?}"));
                        }
                        if !caret_painted(wb.read(cx), cx, window) {
                            return Err("activity did not reset the caret to visible".into());
                        }
                        state.typed = text;
                        state.phase = 3;
                        Ok(false)
                    }
                    3 => {
                        // A non-empty selection suppresses the caret.
                        key(window, cx, "shift-left");
                        let panel = wb.read(cx).files_panel.read(cx);
                        let (a, c) =
                            panel.edit_selection(&panel.state().filer.search_query.clone());
                        if a == c {
                            return Err("shift-left did not create a selection".into());
                        }
                        if caret_painted(wb.read(cx), cx, window) {
                            return Err("open selection still painted a caret".into());
                        }
                        state.selection = (a, c);
                        state.phase = 4;
                        Ok(false)
                    }
                    4 => {
                        // Clicking another control blurs the panel; the stale
                        // active field is cleared and no caret is painted.
                        click(window, cx, point(px(40.0), px(385.0)));
                        state.phase = 5;
                        Ok(false)
                    }
                    _ => {
                        let panel = wb.read(cx).files_panel.read(cx);
                        if panel.active_field() != FilesField::None {
                            return Err(format!(
                                "blur left stale active field: {:?}",
                                panel.active_field()
                            ));
                        }
                        if caret_painted(wb.read(cx), cx, window) {
                            return Err("blurred search still paints a caret".into());
                        }
                        if panel.state().filer.search_query != state.typed {
                            return Err("blur lost the search text".into());
                        }
                        let preserved = panel.edit_selection(&state.typed);
                        if preserved != state.selection {
                            return Err(format!(
                                "blur lost selection data: {preserved:?} != {:?}",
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
    .expect("files caret GUI test failed");
}
