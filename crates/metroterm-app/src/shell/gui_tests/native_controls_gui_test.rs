//! Native GPUI dialog controls: focus, keyboard activation and repeatable labels.
use super::*;
use gpui::{InputEvent, KeyUpEvent, Keystroke};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

struct ControlsProbe {
    first: Arc<AtomicUsize>,
    second: Arc<AtomicUsize>,
}

impl Render for ControlsProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let ui = MetroTheme::for_mode(MetroThemeMode::Dark).ui;
        let first = self.first.clone();
        let second = self.second.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            // Equal labels must not collide as stateful element IDs.
            .child(create_form_label("Repeated", &ui))
            .child(create_form_label("Repeated", &ui))
            .child(
                create_dialog_primary_button("native-primary", &ui)
                    .child("Apply")
                    .on_click(move |_, _, _| {
                        first.fetch_add(1, Ordering::SeqCst);
                    }),
            )
            .child(
                create_dialog_secondary_button("native-secondary", &ui)
                    .child("Cancel")
                    .on_click(move |_, _, _| {
                        second.fetch_add(1, Ordering::SeqCst);
                    }),
            )
    }
}

fn send_key(window: &mut Window, cx: &mut App, name: &'static str) {
    let keystroke = Keystroke::parse(name).unwrap();
    window.dispatch_event(
        KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        }
        .to_platform_input(),
        cx,
    );
    window.dispatch_event(KeyUpEvent { keystroke }.to_platform_input(), cx);
}

#[test]
#[ignore = "requires isolated X11 and a window manager"]
fn dialog_buttons_keep_focus_and_activate_with_keyboard() {
    let first = Arc::new(AtomicUsize::new(0));
    let second = Arc::new(AtomicUsize::new(0));
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    let first_view = first.clone();
    let second_view = second.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(30.0), px(30.0)),
                        size(px(400.0), px(300.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|_| ControlsProbe {
                        first: first_view,
                        second: second_view,
                    })
                },
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut outcome = Err("keyboard control test timed out".to_owned());
            for _ in 0..80 {
                app.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                let step =
                    app.update_window(handle.into(), |_, window, cx| -> Result<bool, String> {
                        match phase {
                            0 if window.is_visible() => {
                                window.focus_next(cx);
                                phase = 1;
                            }
                            1 => {
                                send_key(window, cx, "enter");
                                phase = 2;
                            }
                            2 => {
                                if first.load(Ordering::SeqCst) != 1
                                    || second.load(Ordering::SeqCst) != 0
                                {
                                    return Err("Enter did not activate the first button".into());
                                }
                                // The keyed focus handle must survive a new frame.
                                window.refresh();
                                phase = 3;
                            }
                            3 => {
                                send_key(window, cx, "space");
                                phase = 4;
                            }
                            4 => {
                                if first.load(Ordering::SeqCst) != 2 {
                                    return Err("focus was lost across a redraw".into());
                                }
                                window.focus_next(cx);
                                phase = 5;
                            }
                            5 => {
                                send_key(window, cx, "space");
                                phase = 6;
                            }
                            6 => {
                                if first.load(Ordering::SeqCst) != 2
                                    || second.load(Ordering::SeqCst) != 1
                                {
                                    return Err(
                                        "Tab/Space did not activate the second button".into()
                                    );
                                }
                                return Ok(true);
                            }
                            _ => {}
                        }
                        Ok(false)
                    });
                match step {
                    Ok(Ok(true)) => {
                        outcome = Ok(());
                        break;
                    }
                    Ok(Ok(false)) => {}
                    Ok(Err(error)) => {
                        outcome = Err(format!("phase {phase}: {error}"));
                        break;
                    }
                    Err(error) => {
                        outcome = Err(error.to_string());
                        break;
                    }
                }
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|cx| cx.quit());
        })
        .detach();
    });
    result.lock().unwrap().take().expect("test result").unwrap();
}
