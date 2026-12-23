//! X11 regression for actual workbench input hit-testing and workspace menu actions.
use super::*;
use gpui::{InputEvent, MouseUpEvent};
use std::sync::{Arc, Mutex};

struct InputProbe {
    workbench: Entity<Workbench>,
    focus: FocusHandle,
    masked: bool,
}
impl Render for InputProbe {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wb = self.workbench.read(cx);
        let field = if self.masked {
            ActiveTextInput::LockPassword
        } else {
            ActiveTextInput::NewSessionName
        };
        let text = if self.masked {
            &wb.lock_state.lock_password
        } else {
            &wb.draft_state.draft_session_name
        };
        let content = if self.masked {
            let mask = "•".repeat(text.chars().count());
            let (a, c) = wb.edit_selection(field, text);
            let to_mask = |i| text[..i].chars().count() * '•'.len_utf8();
            render_form_text(
                mask,
                to_mask(c),
                (a != c).then(|| (to_mask(a.min(c)), to_mask(a.max(c)))),
                true,
                to_hsla(wb.theme.ui.ink),
                to_hsla(wb.theme.ui.caret),
                to_hsla(wb.theme.ui.control_focus),
            )
        } else {
            wb.edit_value_view(CaretFocus::new(&self.focus, window), field, text, text)
        };
        let input = if self.masked {
            wb.interactive_masked_value(
                field,
                text,
                content,
                self.workbench.clone(),
                self.focus.clone(),
            )
        } else {
            wb.interactive_edit_value(
                field,
                text.to_owned(),
                0,
                content,
                self.workbench.clone(),
                self.focus.clone(),
            )
        };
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
                create_form_text_input("probe-input", &wb.theme.ui, wb.active_input == field)
                    .w(px(140.0))
                    .child(input),
            )
    }
}

#[test]
#[ignore = "requires isolated X11 and window manager"]
fn double_click_selects_entire_unicode_input_and_replaces_it() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(40.0), px(40.0)),
                        size(px(400.0), px(180.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |_, cx| {
                    let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                    wb.update(cx, |wb, _| {
                        wb.draft_state.draft_session_name = "猫abc长文本1234567890123456789".into()
                    });
                    let focus = cx.focus_handle();
                    cx.new(|cx| {
                        cx.observe(&wb, |_, _, cx| cx.notify()).detach();
                        InputProbe {
                            workbench: wb,
                            focus,
                            masked: false,
                        }
                    })
                },
            )
            .unwrap();
        app.spawn(async move |app| {
            app.background_executor()
                .timer(Duration::from_millis(800))
                .await;
            let mut outcome = Ok(());
            let wb = handle
                .read_with(app, |probe, _| probe.workbench.clone())
                .unwrap();
            let dispatched = app.update_window(handle.into(), |_, window, cx| {
                let position = point(px(50.0), px(32.0));
                window.dispatch_event(
                    MouseDownEvent {
                        button: MouseButton::Left,
                        position,
                        click_count: 2,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                window.dispatch_event(
                    MouseUpEvent {
                        button: MouseButton::Left,
                        position,
                        click_count: 2,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
            });
            if let Err(e) = dispatched {
                outcome = Err(e.to_string());
            }
            let selected = wb.read_with(app, |wb, _| {
                (
                    wb.edit_anchor,
                    wb.edit_cursor,
                    wb.draft_state.draft_session_name.len(),
                )
            });
            if selected != (0, selected.2, selected.2) {
                outcome = Err(format!("selection mismatch: {selected:?}"));
            }
            let _ = handle.update(app, |_, window, cx| {
                wb.update(cx, |wb, cx| {
                    gpui::EntityInputHandler::replace_text_in_range(wb, None, "替换", window, cx)
                });
            });
            if wb.read_with(app, |wb, _| wb.draft_state.draft_session_name.clone()) != "替换" {
                outcome = Err("typing did not replace the complete selection".into());
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result.lock().unwrap().take().unwrap().unwrap();
}

#[test]
#[ignore = "requires isolated X11 and local PTYs"]
fn window_menu_actions_preserve_workspace_and_use_close_confirmation() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    show: true,
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
            )
            .unwrap();
        app.spawn(async move |app| {
            app.background_executor()
                .timer(Duration::from_millis(800))
                .await;
            let result = handle
                .update(app, |wb, window, cx| -> Result<(), String> {
                    let original = wb
                        .tabs
                        .first()
                        .map(|tab| tab.id.clone())
                        .ok_or("missing original tab")?;
                    wb.execute_top_menu_code(300, window, cx);
                    if wb.windows.len() != 2 || wb.current_window != 1 {
                        return Err("New Window did not create and select workspace".into());
                    }
                    wb.execute_top_menu_code(303, window, cx);
                    if wb.current_window != 0 || wb.tabs.first().map(|t| &t.id) != Some(&original) {
                        return Err("Previous Window did not preserve the first workspace".into());
                    }
                    wb.execute_top_menu_code(1001, window, cx);
                    if wb.current_window != 1 {
                        return Err("workspace list did not switch".into());
                    }
                    wb.execute_top_menu_code(301, window, cx);
                    if !matches!(wb.dialog_state.window_dialog, Some(WindowDialog::Rename(1))) {
                        return Err("Rename Window did not open rename dialog".into());
                    }
                    wb.cancel_window_dialog(window, cx);
                    wb.execute_top_menu_code(302, window, cx);
                    if !matches!(wb.dialog_state.window_dialog, Some(WindowDialog::Close(1)))
                        || wb.windows.len() != 2
                    {
                        return Err("Close Window bypassed confirmation".into());
                    }
                    wb.cancel_window_dialog(window, cx);
                    wb.execute_top_menu_code(304, window, cx);
                    if wb.current_window != 0 {
                        return Err("Next Window did not wrap".into());
                    }
                    Ok(())
                })
                .map_err(|e| e.to_string())
                .and_then(|result| result);
            *output.lock().unwrap() = Some(result);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result.lock().unwrap().take().unwrap().unwrap();
}

#[test]
#[ignore = "requires isolated X11 and a window manager"]
fn long_input_scrolls_and_supports_mouse_keyboard_and_ime() {
    use gpui::Keystroke;
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(40.0), px(40.0)),
                        size(px(400.0), px(180.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |window, cx| {
                    let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                    wb.update(cx, |wb, _| {
                        wb.draft_state.draft_session_name =
                            "start_猫_012345678901234567890123456789_end".into();
                        wb.active_input = ActiveTextInput::NewSessionName;
                        wb.edit_field = wb.active_input;
                        wb.edit_cursor = wb.draft_state.draft_session_name.len();
                        wb.edit_anchor = wb.edit_cursor;
                    });
                    let focus = cx.focus_handle();
                    window.focus(&focus, cx);
                    cx.new(|cx| {
                        cx.observe(&wb, |_, _, cx| cx.notify()).detach();
                        InputProbe {
                            workbench: wb,
                            focus,
                            masked: false,
                        }
                    })
                },
            )
            .unwrap();
        app.spawn(async move |app| {
            let wb = handle.read_with(app, |v, _| v.workbench.clone()).unwrap();
            let mut result = Err("input test timed out".to_owned());
            for phase in 0..12 {
                app.background_executor()
                    .timer(Duration::from_millis(220))
                    .await;
                let r = app.update_window(handle.into(), |_, window, cx| -> Result<(), String> {
                    let key = |name: &'static str, window: &mut Window, cx: &mut App| {
                        window.dispatch_event(
                            KeyDownEvent {
                                keystroke: Keystroke::parse(name).unwrap(),
                                is_held: false,
                                prefer_character_input: false,
                            }
                            .to_platform_input(),
                            cx,
                        );
                    };
                    let click = |x: f32, count: usize, window: &mut Window, cx: &mut App| {
                        let position = point(px(x), px(32.0));
                        window.dispatch_event(
                            MouseDownEvent {
                                button: MouseButton::Left,
                                position,
                                click_count: count,
                                ..Default::default()
                            }
                            .to_platform_input(),
                            cx,
                        );
                        window.dispatch_event(
                            MouseUpEvent {
                                button: MouseButton::Left,
                                position,
                                click_count: count,
                                ..Default::default()
                            }
                            .to_platform_input(),
                            cx,
                        );
                    };
                    match phase {
                        0 => {
                            let offset = wb
                                .read(cx)
                                .text_viewports
                                .borrow()
                                .get(&ActiveTextInput::NewSessionName)
                                .map(|v| v.offset() / px(1.0))
                                .unwrap_or(0.0);
                            if offset <= 0.0 {
                                return Err(format!("long text did not scroll to caret: {offset}"));
                            }
                            click(145.0, 1, window, cx);
                        }
                        1 => {
                            let cursor = wb.read(cx).edit_cursor;
                            if cursor < 15 {
                                return Err(format!("click ignored horizontal offset: {cursor}"));
                            }
                            key("home", window, cx);
                        }
                        2 => {
                            let offset = wb
                                .read(cx)
                                .text_viewports
                                .borrow()
                                .get(&ActiveTextInput::NewSessionName)
                                .unwrap()
                                .offset()
                                / px(1.0);
                            if offset > 0.1 || wb.read(cx).edit_cursor != 0 {
                                return Err(format!("Home did not reveal start: offset={offset}"));
                            }
                            key("shift-right", window, cx);
                        }
                        3 => {
                            if wb.read(cx).edit_selection(
                                ActiveTextInput::NewSessionName,
                                &wb.read(cx).draft_state.draft_session_name,
                            ) != (0, 1)
                            {
                                return Err("shift-right did not select".into());
                            }
                            key("ctrl-c", window, cx);
                            key("end", window, cx);
                            key("ctrl-v", window, cx);
                        }
                        4 => {
                            if !wb.read(cx).draft_state.draft_session_name.ends_with("ends") {
                                return Err("copy/paste did not insert copied selection".into());
                            }
                            click(80.0, 2, window, cx);
                        }
                        5 => {
                            let state = wb.read(cx);
                            if state.edit_anchor != 0
                                || state.edit_cursor != state.draft_state.draft_session_name.len()
                            {
                                return Err("double click did not select entire text".into());
                            }
                            wb.update(cx, |wb, cx| {
                                gpui::EntityInputHandler::replace_text_in_range(
                                    wb,
                                    None,
                                    "👩‍💻e\u{301}",
                                    window,
                                    cx,
                                )
                            });
                        }
                        6 => {
                            if wb.read(cx).draft_state.draft_session_name != "👩‍💻e\u{301}" {
                                return Err("IME did not replace selection".into());
                            }
                            key("backspace", window, cx);
                        }
                        7 => {
                            if wb.read(cx).draft_state.draft_session_name != "👩‍💻" {
                                return Err("Backspace split a combining grapheme".into());
                            }
                            key("backspace", window, cx);
                            if !wb.read(cx).draft_state.draft_session_name.is_empty() {
                                return Err("Backspace split an emoji grapheme".into());
                            }
                            wb.update(cx, |wb, cx| {
                                wb.draft_state.draft_session_name = "abcdefghij".into();
                                wb.edit_anchor = 0;
                                wb.edit_cursor = 0;
                                cx.notify();
                            });
                        }
                        8 => {
                            let start = point(px(30.0), px(32.0));
                            let end = point(px(72.0), px(32.0));
                            window.dispatch_event(
                                MouseDownEvent {
                                    button: MouseButton::Left,
                                    position: start,
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                            window.dispatch_event(
                                MouseMoveEvent {
                                    position: end,
                                    pressed_button: Some(MouseButton::Left),
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                            window.dispatch_event(
                                MouseUpEvent {
                                    button: MouseButton::Left,
                                    position: end,
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        }
                        9 => {
                            let state = wb.read(cx);
                            if state.edit_anchor == state.edit_cursor {
                                return Err("mouse drag did not select text".into());
                            }
                            let selected_len = state.edit_anchor.abs_diff(state.edit_cursor);
                            key("ctrl-x", window, cx);
                            if wb.read(cx).draft_state.draft_session_name.len() != 10 - selected_len
                            {
                                return Err("cut did not remove the selected text".into());
                            }
                            key("ctrl-v", window, cx);
                            if wb.read(cx).draft_state.draft_session_name != "abcdefghij" {
                                return Err("paste did not restore cut text".into());
                            }
                        }
                        10 => {
                            key("ctrl-a", window, cx);
                            wb.update(cx, |wb, cx| {
                                gpui::EntityInputHandler::replace_and_mark_text_in_range(
                                    wb,
                                    None,
                                    "猫ab",
                                    Some(1..3),
                                    window,
                                    cx,
                                )
                            });
                        }
                        _ => {
                            let state = wb.read(cx);
                            if state.draft_state.draft_session_name != "猫ab"
                                || state.edit_anchor != "猫".len()
                                || state.edit_cursor != "猫ab".len()
                                || state.ime_marked != Some(0.."猫ab".len())
                            {
                                return Err("IME marked text or UTF-16 selection mismatch".into());
                            }
                        }
                    }
                    Ok(())
                });
                match r {
                    Ok(Ok(())) if phase == 11 => {
                        result = Ok(());
                        break;
                    }
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        result = Err(format!("phase {phase}: {e}"));
                        break;
                    }
                    Err(e) => {
                        result = Err(e.to_string());
                        break;
                    }
                }
            }
            *output.lock().unwrap() = Some(result);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result.lock().unwrap().take().unwrap().unwrap();
}

#[test]
#[ignore = "requires isolated X11 and a window manager"]
fn masked_input_supports_pointer_selection_without_disclosing_password() {
    use gpui::{EntityInputHandler, Keystroke};
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(40.0), px(40.0)),
                        size(px(400.0), px(180.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |window, cx| {
                    let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                    wb.update(cx, |wb, _| {
                        wb.lock_state.lock_password = "a猫b".into();
                        wb.active_input = ActiveTextInput::LockPassword;
                        wb.edit_field = wb.active_input;
                        wb.edit_cursor = wb.lock_state.lock_password.len();
                        wb.edit_anchor = wb.edit_cursor;
                    });
                    let focus = cx.focus_handle();
                    window.focus(&focus, cx);
                    cx.new(|cx| {
                        cx.observe(&wb, |_, _, cx| cx.notify()).detach();
                        InputProbe {
                            workbench: wb,
                            focus,
                            masked: true,
                        }
                    })
                },
            )
            .unwrap();
        app.spawn(async move |app| {
            let wb = handle.read_with(app, |v, _| v.workbench.clone()).unwrap();
            let mut result = Err("masked input test timed out".to_owned());
            for phase in 0..4 {
                app.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let r = app.update_window(handle.into(), |_, window, cx| -> Result<(), String> {
                    let click = |x: f32, count: usize, window: &mut Window, cx: &mut App| {
                        let position = point(px(x), px(32.0));
                        window.dispatch_event(
                            MouseDownEvent {
                                button: MouseButton::Left,
                                position,
                                click_count: count,
                                ..Default::default()
                            }
                            .to_platform_input(),
                            cx,
                        );
                        window.dispatch_event(
                            MouseUpEvent {
                                button: MouseButton::Left,
                                position,
                                click_count: count,
                                ..Default::default()
                            }
                            .to_platform_input(),
                            cx,
                        );
                    };
                    match phase {
                        0 => click(30.0, 1, window, cx),
                        1 => {
                            if wb.read(cx).edit_cursor >= wb.read(cx).lock_state.lock_password.len()
                            {
                                return Err("password click did not position caret".into());
                            }
                            click(40.0, 2, window, cx);
                        }
                        2 => {
                            let state = wb.read(cx);
                            if state.edit_anchor != 0
                                || state.edit_cursor != state.lock_state.lock_password.len()
                            {
                                return Err("password double click did not select all".into());
                            }
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                "sentinel".into(),
                            ));
                            window.dispatch_event(
                                KeyDownEvent {
                                    keystroke: Keystroke::parse("ctrl-c").unwrap(),
                                    is_held: false,
                                    prefer_character_input: false,
                                }
                                .to_platform_input(),
                                cx,
                            );
                            if cx.read_from_clipboard().and_then(|v| v.text()).as_deref()
                                != Some("sentinel")
                            {
                                return Err("password leaked to clipboard".into());
                            }
                            let exposed = wb.update(cx, |wb, cx| {
                                wb.text_for_range(0..3, &mut None, window, cx)
                            });
                            if exposed.is_some() {
                                return Err("password leaked to input method".into());
                            }
                            wb.update(cx, |wb, cx| {
                                wb.replace_text_in_range(None, "新", window, cx)
                            });
                        }
                        _ => {
                            if wb.read(cx).lock_state.lock_password != "新" {
                                return Err("password replacement did not use selection".into());
                            }
                        }
                    }
                    Ok(())
                });
                match r {
                    Ok(Ok(())) if phase == 3 => {
                        result = Ok(());
                        break;
                    }
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        result = Err(format!("phase {phase}: {e}"));
                        break;
                    }
                    Err(e) => {
                        result = Err(e.to_string());
                        break;
                    }
                }
            }
            *output.lock().unwrap() = Some(result);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result.lock().unwrap().take().unwrap().unwrap();
}

/// Exercise real glyph clipping: the string is intentionally wider than the row.
struct SelectPaddingProbe;
impl Render for SelectPaddingProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().p(px(20.0)).flex().flex_col().children(
            MetroThemeMode::ALL
                .into_iter()
                .enumerate()
                .map(|(i, theme)| {
                    let ui = MetroTheme::for_mode(theme).ui;
                    create_select_option(("padding-option", i), &ui, true)
                        .w(px(100.0))
                        .child(create_select_value("WWWWWWWWWWWWWWWWWWWWWWWWWWWWWW"))
                }),
        )
    }
}

#[test]
#[ignore = "requires isolated X11, ImageMagick and a window manager"]
fn select_option_long_text_stays_out_of_padding_in_all_themes() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(50.0), px(50.0)), size(px(220.0), px(150.0)),
                ))),
                show: true,
                ..Default::default()
            },
            |_, cx| cx.new(|_| SelectPaddingProbe),
        ).unwrap();
        app.spawn(async move |app| {
            app.background_executor().timer(Duration::from_millis(1200)).await;
            let origin = app.update_window(handle.into(), |_, window, _| window.bounds().origin);
            let outcome = (|| -> Result<(), String> {
                let origin = origin.map_err(|e| e.to_string())?;
                let x = (f32::from(origin.x) + 20.0).round() as i32;
                let y = (f32::from(origin.y) + 20.0).round() as i32;
                let crop = format!("100x78+{x}+{y}");
                let capture = std::process::Command::new("import")
                    .args(["-window", "root", "-crop", &crop, "-depth", "8", "rgb:-"])
                    .output().map_err(|e| e.to_string())?;
                if !capture.status.success() || capture.stdout.len() != 100 * 78 * 3 {
                    return Err(format!("screenshot failed: {} bytes, {}", capture.stdout.len(), String::from_utf8_lossy(&capture.stderr)));
                }
                let pixel = |x: usize, y: usize| &capture.stdout[(y * 100 + x) * 3..(y * 100 + x) * 3 + 3];
                for row in 0..3 {
                    let top = row * 26;
                    let background = pixel(4, top + 13);
                    let mut ink = false;
                    for y in top + 2..top + 24 {
                        for x in 2..98 {
                            let value = pixel(x, y);
                            if !(10..90).contains(&x) && value != background {
                                return Err(format!("theme {row}: glyph or other paint inside padding at {x},{y}: {value:?} != {background:?}"));
                            }
                            if (10..90).contains(&x) && value != background { ink = true; }
                        }
                    }
                    if !ink { return Err(format!("theme {row}: no text detected")); }
                }
                Ok(())
            })();
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        }).detach();
    });
    result.lock().unwrap().take().unwrap().unwrap();
}

/// Layout probes use long labels and the real trailing SVG, in each theme.
struct SelectSpacingProbe {
    labels: Vec<Rc<Cell<Option<Bounds<Pixels>>>>>,
    icons: Vec<Rc<Cell<Option<Bounds<Pixels>>>>>,
}
impl Render for SelectSpacingProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().p(px(20.0)).flex().flex_col().gap(px(8.0)).children(
            MetroThemeMode::ALL
                .into_iter()
                .enumerate()
                .flat_map(|(theme_index, theme)| {
                    let ui = MetroTheme::for_mode(theme).ui;
                    let labels = self.labels.clone();
                    let icons = self.icons.clone();
                    (0..3)
                        .map(move |case| {
                            let i = theme_index * 3 + case;
                            let label_probe = labels[i].clone();
                            let icon_probe = icons[i].clone();
                            let label = create_select_value("WWWWWWWWWWWWWWWWWWWWWWWWWWWWWW")
                                .relative()
                                .child(
                                    canvas(
                                        move |bounds, _, _| label_probe.set(Some(bounds)),
                                        |_, (), _, _| {},
                                    )
                                    .absolute()
                                    .size_full(),
                                );
                            // This records the fixed-size indicator's exact rectangle while retaining the
                            // same flex constraints as the direct SVG used in production.
                            let icon = div()
                                .relative()
                                .size(px(14.0))
                                .flex_shrink_0()
                                .child(
                                    canvas(
                                        move |bounds, _, _| icon_probe.set(Some(bounds)),
                                        |_, (), _, _| {},
                                    )
                                    .absolute()
                                    .size_full(),
                                )
                                .child(create_select_indicator(
                                    IconName::ChevronDown,
                                    14.0,
                                    to_hsla(ui.muted),
                                ));
                            match case {
                                0 => create_select_trigger(("select-spacing", i), &ui, false)
                                    .w(px(75.0))
                                    .child(label)
                                    .child(icon)
                                    .into_any_element(),
                                1 => create_select_trigger(("select-spacing", i), &ui, false)
                                    .w(px(110.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                create_icon(
                                                    IconName::Folder,
                                                    14.0,
                                                    to_hsla(ui.muted),
                                                )
                                                .flex_shrink_0(),
                                            )
                                            .child(label),
                                    )
                                    .child(icon)
                                    .into_any_element(),
                                _ => create_select_option(("select-spacing", i), &ui, true)
                                    .w(px(110.0))
                                    .child(label)
                                    .child(icon)
                                    .into_any_element(),
                            }
                        })
                        .collect::<Vec<_>>()
                }),
        )
    }
}

#[test]
#[ignore = "requires isolated X11 and a window manager"]
fn select_long_labels_leave_space_for_trailing_icons_in_all_themes() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let labels: Vec<_> = (0..9).map(|_| Rc::new(Cell::new(None))).collect();
        let icons: Vec<_> = (0..9).map(|_| Rc::new(Cell::new(None))).collect();
        let label_results = labels.clone();
        let icon_results = icons.clone();
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(50.0), px(50.0)),
                        size(px(220.0), px(380.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |_, cx| cx.new(|_| SelectSpacingProbe { labels, icons }),
            )
            .unwrap();
        app.spawn(async move |app| {
            app.background_executor()
                .timer(Duration::from_millis(1200))
                .await;
            let outcome = (|| -> Result<(), String> {
                for i in 0..9 {
                    let label = label_results[i]
                        .get()
                        .ok_or(format!("label {i} was not laid out"))?;
                    let icon = icon_results[i]
                        .get()
                        .ok_or(format!("icon {i} was not laid out"))?;
                    let gap = f32::from(icon.origin.x - label.right());
                    if gap < term_ui::METRO_SPACE_RELATED - 0.1 {
                        return Err(format!("case {i}: label/icon gap {gap}px"));
                    }
                    if icon.size.width != px(14.0) || label.size.width <= px(0.0) {
                        return Err(format!(
                            "case {i}: icon or label width invalid: {label:?} {icon:?}"
                        ));
                    }
                }
                // Screen pixels must show that the right indicator actually painted at its
                // reserved location, and the adjoining gap contains no text or icon paint.
                let origin = app
                    .update_window(handle.into(), |_, window, _| window.bounds().origin)
                    .map_err(|e| e.to_string())?;
                let x = f32::from(origin.x + px(20.0)).round() as i32;
                let y = f32::from(origin.y + px(20.0)).round() as i32;
                let capture = std::process::Command::new("import")
                    .args([
                        "-window",
                        "root",
                        "-crop",
                        &format!("110x298+{x}+{y}"),
                        "-depth",
                        "8",
                        "rgb:-",
                    ])
                    .output()
                    .map_err(|e| e.to_string())?;
                if !capture.status.success() || capture.stdout.len() != 110 * 298 * 3 {
                    return Err("screenshot capture failed".into());
                }
                let pixel =
                    |x: usize, y: usize| &capture.stdout[(y * 110 + x) * 3..(y * 110 + x) * 3 + 3];
                for i in 0..9 {
                    let label = label_results[i].get().unwrap();
                    let icon = icon_results[i].get().unwrap();
                    let left = (f32::from(label.right()) - 20.0).ceil() as usize;
                    let right = (f32::from(icon.origin.x) - 20.0).floor() as usize;
                    let top = i * 34;
                    let bg = pixel(right - 1, top + 13);
                    for y in top + 3..top + 23 {
                        for x in left..right {
                            if pixel(x, y) != bg {
                                return Err(format!(
                                    "case {i}: painted inside text/icon gap at {x},{y}"
                                ));
                            }
                        }
                    }
                    let mut painted = false;
                    for y in top + 5..top + 22 {
                        for x in right..right + 14 {
                            if pixel(x, y) != bg {
                                painted = true;
                            }
                        }
                    }
                    if !painted {
                        return Err(format!("case {i}: indicator missing"));
                    }
                }
                Ok(())
            })();
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result.lock().unwrap().take().unwrap().unwrap();
}

#[test]
#[ignore = "requires isolated X11 and local PTYs"]
fn session_menu_save_as_and_recent_actions_preserve_running_tab() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app.open_window(WindowOptions { show: true, ..Default::default() },
            |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx))).unwrap();
        app.spawn(async move |app| {
            app.background_executor().timer(Duration::from_millis(800)).await;
            let result = async {
                let (original, active_id, n_tabs, n_profiles) = handle.update(app, |wb, window, cx| -> Result<_, String> {
                    let profile = wb.tabs.get(wb.active_tab_idx).ok_or("missing tab")?.profile.clone();
                    let active_id = wb.tabs[wb.active_tab_idx].id.clone();
                    let n_tabs = wb.tabs.len();
                    let n_profiles = wb.explorer_tree(cx).profiles.len();
                    wb.execute_top_menu_code(17, window, cx);
                    if wb.draft_state.saving_as_profile.as_ref().map(|p| &p.id) != Some(&profile.id)
                        || wb.draft_state.editing_profile_id.is_some()
                        || wb.draft_state.draft_transport != profile.transport
                        || wb.draft_state.draft_parent_folder != profile.folder_id {
                        return Err("save as failed to prefill an independent draft".into());
                    }
                    wb.draft_state.draft_session_name = "Saved menu copy".into();
                    Ok((profile, active_id, n_tabs, n_profiles))
                }).map_err(|e| e.to_string())??;
                app.background_executor().timer(Duration::from_millis(500)).await;
                let copy = handle.update(app, |wb, _, cx| -> Result<_, String> {
                    wb.submit_new_session_draft(cx);
                    if wb.tabs.len() != n_tabs || wb.tabs[wb.active_tab_idx].id != active_id {
                        return Err("saving a profile unexpectedly opened or changed the running view".into());
                    }
                    if wb.explorer_tree(cx).profiles.len() != n_profiles + 1 { return Err("profile was not added".into()); }
                    let copy = wb.explorer_tree(cx).profiles.iter().find(|p| p.name == "Saved menu copy").cloned().ok_or("copy missing")?;
                    if copy.id == original.id || copy.transport != original.transport || copy.shell != original.shell
                        || copy.initial_cwd != original.initial_cwd || copy.folder_id != original.folder_id {
                        return Err("copy did not preserve source profile or has the same identity".into());
                    }
                    wb.spawn_tab_from_profile(copy.clone(), cx);
                    if wb.explorer_panel.read(cx).state().recent_profile_ids.first() != Some(&copy.id) { return Err("opened profile not first in recent".into()); }
                    wb.persist_workspaces(cx);
                    Ok(copy)
                }).map_err(|e| e.to_string())??;
                app.background_executor().timer(Duration::from_millis(500)).await;
                handle.update(app, |wb, window, cx| -> Result<(), String> {
                    let rows = wb.build_submenu_rows(SubMenuId::Recent, &*cx);
                    if !rows.iter().any(|r| matches!(r, TopMenuRow::Item { code: 200, label, .. } if label == "Saved menu copy")) {
                        return Err("recent submenu does not reflect last opened profile".into());
                    }
                    let count = wb.tabs.len();
                    wb.execute_top_menu_code(200, window, cx);
                    if wb.tabs.len() != count + 1 || wb.tabs[wb.active_tab_idx].profile.id != copy.id {
                        return Err("recent submenu failed to open its actual profile".into());
                    }
                    wb.execute_top_menu_code(219, window, cx);
                    if !wb.explorer_panel.read(cx).state().recent_profile_ids.is_empty() { return Err("recent clear did not clear".into()); }
                    if !wb.build_top_menu_rows(TopMenu::Session, &*cx).iter().any(|r| matches!(r, TopMenuRow::Item { code: 5, disabled: true, .. })) {
                        return Err("empty recent menu is not disabled".into());
                    }
                    let bytes = std::fs::read(Workbench::persistence_path().ok_or("missing persistence path")?).map_err(|e| e.to_string())?;
                    let saved: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                    if saved["recent_profile_ids"].as_array().is_none_or(|v| !v.is_empty()) {
                        return Err("cleared recent list was not persisted".into());
                    }
                    for tab in &wb.tabs { tab.primary_view.read(cx).session.shutdown(); }
                    Ok(())
                }).map_err(|e| e.to_string())??;
                Ok(())
            }.await;
            *output.lock().unwrap() = Some(result);
            app.update(|app| app.quit());
        }).detach();
    });
    result.lock().unwrap().take().unwrap().unwrap();
}
