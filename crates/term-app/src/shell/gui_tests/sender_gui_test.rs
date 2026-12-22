//! Linux X11 Sender integration with independently running local PTYs.
use super::*;
use std::sync::{Arc, Mutex};
use term_sender::{ActiveField, NumberField, SendGranularity, SenderTargetMode};

fn count(view: &Entity<TerminalView>, text: &str, cx: &App) -> usize {
    view.read(cx)
        .snapshot
        .rows
        .iter()
        .filter(|row| row.text.contains(text))
        .count()
}

#[test]
#[ignore = "requires isolated X11 and real local PTYs"]
fn all_targets_continue_in_background_workspace_without_sending_to_new_workspace() {
    run_gui_phases(
        150,
        Duration::from_millis(100),
        |_| {},
        WindowOptions {
            show: true,
            ..Default::default()
        },
        |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
        0u32,
        "timed out".to_owned(),
        Some(Box::new(|phase| *phase)),
        move |phase, app, handle| {
            update_workbench(handle, app, |wb, window, cx| -> Result<bool, String> {
                match *phase {
                    0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                        let p = wb.tabs[0].profile.clone();
                        wb.spawn_tab_from_profile(p, cx);
                        *phase = 1;
                    }
                    1 if wb.tabs.len() == 2
                        && wb.tabs[1].primary_view.read(cx).session.is_alive() =>
                    {
                        wb.sender_update(cx, |panel| {
                            panel.state_mut().buffer = "printf 'BOTH_%s\\n' PASS".into()
                        });
                        wb.sender_update(cx, |panel| panel.state_mut().repeat_count = 2);
                        wb.sender_update(cx, |panel| panel.state_mut().line_interval_ms = 350);
                        wb.sender_update(cx, |panel| {
                            panel.state_mut().target_mode = SenderTargetMode::All
                        });
                        wb.dispatch_sender(cx);
                        if !wb.sender_state(cx).is_running {
                            return Err("send did not start".into());
                        }
                        wb.new_window(window, cx);
                        *phase = 2;
                    }
                    2 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                        let old = wb.windows[0]
                            .state
                            .as_ref()
                            .ok_or("missing background workspace")?;
                        if !term_sender::snapshot_is_running(&old.sender_state)
                            && old
                                .tabs
                                .iter()
                                .all(|t| count(&t.primary_view, "BOTH_PASS", cx) == 2)
                        {
                            if count(&wb.tabs[0].primary_view, "BOTH_PASS", cx) != 0 {
                                return Err("sent to unrelated workspace".into());
                            }
                            wb.tabs[0].primary_view.read(cx).session.shutdown();
                            wb.switch_window(0, window, cx);
                            for t in &wb.tabs {
                                t.primary_view.read(cx).session.shutdown();
                            }
                            return Ok(true);
                        }
                    }
                    _ => {}
                }
                Ok(false)
            })
        },
        None,
    )
    .expect("Sender background targets");
}

#[test]
#[ignore = "requires isolated X11 and a real local PTY"]
fn stopped_old_run_and_reconnected_session_never_receive_delayed_chunks() {
    run_gui_phases(
        180,
        Duration::from_millis(100),
        |_| {},
        WindowOptions {
            show: true,
            ..Default::default()
        },
        |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
        0u32,
        "timed out".to_owned(),
        Some(Box::new(|phase| *phase)),
        move |phase, app, handle| {
            let mut wait = None;

            update_workbench(handle, app, |wb, _, cx| -> Result<bool, String> {
                let view = wb.tabs[0].primary_view.clone();
                match *phase {
                    0 if view.read(cx).session.is_alive() => {
                        wb.sender_update(cx, |panel| {
                            panel.state_mut().buffer = "printf 'OLD_%s\\n' ONCE".into()
                        });
                        wb.sender_update(cx, |panel| panel.state_mut().repeat_count = 2);
                        wb.sender_update(cx, |panel| panel.state_mut().line_interval_ms = 1300);
                        wb.dispatch_sender(cx);
                        *phase = 1;
                    }
                    1 if count(&view, "OLD_ONCE", cx) == 1 => {
                        wb.sender_panel.update(cx, |panel, pcx| panel.stop_run(pcx));
                        wb.sender_update(cx, |panel| {
                            panel.state_mut().buffer = "printf 'NEW_%s\\n' ONCE".into()
                        });
                        wb.sender_update(cx, |panel| panel.state_mut().repeat_count = 1);
                        wb.dispatch_sender(cx);
                        wait = Some(Instant::now());
                        *phase = 2;
                    }
                    2 if wait.unwrap().elapsed() > Duration::from_millis(1500) => {
                        if count(&view, "OLD_ONCE", cx) != 1 || count(&view, "NEW_ONCE", cx) != 1 {
                            return Err("cancelled run leaked or new run stopped".into());
                        }
                        wb.sender_update(cx, |panel| {
                            panel.state_mut().buffer = "printf 'EPOCH_%s\\n' ONCE".into()
                        });
                        wb.sender_update(cx, |panel| panel.state_mut().repeat_count = 2);
                        wb.sender_update(cx, |panel| panel.state_mut().line_interval_ms = 1300);
                        wb.dispatch_sender(cx);
                        *phase = 3;
                    }
                    3 if count(&view, "EPOCH_ONCE", cx) == 1 => {
                        view.read(cx).session.reconnect();
                        wait = Some(Instant::now());
                        *phase = 4;
                    }
                    4 if wait.unwrap().elapsed() > Duration::from_millis(1500)
                        && view.read(cx).session.is_alive() =>
                    {
                        if count(&view, "EPOCH_ONCE", cx) != 1 || wb.sender_state(cx).is_running {
                            return Err("old schedule sent to reconnected PTY".into());
                        }
                        view.read(cx).session.shutdown();
                        return Ok(true);
                    }
                    _ => {}
                }
                Ok(false)
            })
        },
        None,
    )
    .expect("Sender run generations");
}

#[test]
#[ignore = "requires isolated X11 and real PTYs"]
fn character_mode_targets_only_selected_session_without_implicit_enter() {
    run_gui_phases(
        200,
        Duration::from_millis(100),
        |_| {},
        WindowOptions {
            show: true,
            ..Default::default()
        },
        |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
        0u32,
        "timed out".to_owned(),
        Some(Box::new(|phase| *phase)),
        move |phase, app, handle| {
            let mut start = None;

            update_workbench(handle, app, |wb, _, cx| -> Result<bool, String> {
                match *phase {
                    0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                        let p = wb.tabs[0].profile.clone();
                        wb.spawn_tab_from_profile(p, cx);
                        *phase = 1;
                    }
                    1 if wb.tabs.len() == 2
                        && wb.tabs[1].primary_view.read(cx).session.is_alive() =>
                    {
                        wb.sender_update(cx, |panel| {
                            panel.state_mut().granularity = SendGranularity::Char
                        });
                        wb.sender_update(cx, |panel| panel.state_mut().char_interval_ms = 20);
                        wb.sender_update(cx, |panel| {
                            panel.state_mut().target_mode = SenderTargetMode::Select
                        });
                        let selected = wb.tabs[0].id.clone();
                        wb.sender_update(cx, |panel| {
                            panel.state_mut().selected_tab_ids = vec![selected];
                        });
                        wb.sender_update(cx, |panel| {
                            panel.state_mut().buffer = "printf 'CHAR_%s\\n' PASS".into()
                        });
                        wb.dispatch_sender(cx);
                        *phase = 2;
                    }
                    2 if !wb.sender_state(cx).is_running => {
                        if count(&wb.tabs[0].primary_view, "CHAR_PASS", cx) != 0
                            || count(&wb.tabs[1].primary_view, "CHAR_PASS", cx) != 0
                        {
                            return Err("character mode added Enter or used wrong target".into());
                        }
                        wb.tabs[0]
                            .primary_view
                            .read(cx)
                            .session
                            .send_raw(b"\r".to_vec());
                        *phase = 3;
                    }
                    3 if count(&wb.tabs[0].primary_view, "CHAR_PASS", cx) == 1 => {
                        if count(&wb.tabs[1].primary_view, "CHAR_PASS", cx) != 0 {
                            return Err("unselected session received input".into());
                        }
                        wb.tabs[1].primary_view.read(cx).session.disconnect();
                        start = Some(Instant::now());
                        *phase = 4;
                    }
                    4 if !wb.tabs[1].primary_view.read(cx).session.is_alive()
                        && start.unwrap().elapsed() > Duration::from_millis(100) =>
                    {
                        wb.sender_update(cx, |panel| {
                            panel.state_mut().target_mode = SenderTargetMode::All
                        });
                        wb.sender_update(cx, |panel| {
                            panel.state_mut().granularity = SendGranularity::Line
                        });
                        wb.sender_update(cx, |panel| {
                            panel.state_mut().buffer = "printf 'OFF_%s\\n' NEVER".into()
                        });
                        wb.dispatch_sender(cx);
                        if wb.sender_state(cx).is_running {
                            return Err("offline target was accepted".into());
                        }
                        start = Some(Instant::now());
                        *phase = 5;
                    }
                    5 if start.unwrap().elapsed() > Duration::from_millis(300) => {
                        if count(&wb.tabs[0].primary_view, "OFF_NEVER", cx) != 0 {
                            return Err(
                                "partial send to online target despite offline target".into()
                            );
                        }
                        for tab in &wb.tabs {
                            tab.primary_view.read(cx).session.shutdown();
                        }
                        return Ok(true);
                    }
                    _ => {}
                }
                Ok(false)
            })
        },
        None,
    )
    .expect("Sender char and targets");
}

#[test]
#[ignore = "requires isolated X11 and a local PTY"]
fn sender_file_drop_replaces_selection_with_quoted_paths() {
    use gpui::InputEvent;
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(30.0), px(30.0)),
                        size(px(1100.0), px(720.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut position = point(px(0.0), px(0.0));
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..120 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if phase == 1 {
                    let r = app.update_window(handle.into(), |_, window, cx| {
                        let paths = gpui::ExternalPaths(
                            [
                                std::path::PathBuf::from("/tmp/a b"),
                                std::path::PathBuf::from("/tmp/o'brien"),
                            ]
                            .into_iter()
                            .collect(),
                        );
                        window.dispatch_event(
                            gpui::FileDropEvent::Entered { position, paths }.to_platform_input(),
                            cx,
                        );
                        window.dispatch_event(
                            gpui::FileDropEvent::Submit { position }.to_platform_input(),
                            cx,
                        );
                    });
                    if let Err(e) = r {
                        outcome = Err(e.to_string());
                        break;
                    }
                    phase = 2;
                    continue;
                }
                let r = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            let b = wb.sender_panel.read(cx).scroll_handle().bounds();
                            if b.size.width > px(10.0) && b.size.height > px(10.0) {
                                wb.sender_panel.update(cx, |panel, pcx| {
                                    panel.state_mut().buffer = "run PLACEHOLDER done".into();
                                    panel.activate_editor(pcx);
                                    panel.set_edit_selection(4, 15);
                                });
                                let focus = wb.sender_panel.read(cx).focus_handle();
                                window.focus(&focus, cx);
                                position = b.origin + point(px(50.0), px(20.0));
                                cx.notify();
                                phase = 1;
                            }
                        }
                        2 => {
                            if wb.sender_state(cx).buffer
                                == "run '/tmp/a b' '/tmp/o'\\''brien' done"
                            {
                                if wb.sender_state(cx).cursor
                                    != "run '/tmp/a b' '/tmp/o'\\''brien'".len()
                                {
                                    return Err("cursor not placed after paths".into());
                                }
                                wb.tabs[0].primary_view.read(cx).session.shutdown();
                                return Ok(true);
                            }
                            return Err(format!(
                                "unexpected sender buffer: {:?}, active={:?}",
                                wb.sender_state(cx).buffer,
                                wb.sender_panel.read(cx).active_field()
                            ));
                        }
                        _ => {}
                    }
                    Ok(false)
                });
                match r {
                    Ok(Ok(true)) => {
                        outcome = Ok(());
                        break;
                    }
                    Ok(Ok(false)) => {}
                    Ok(Err(e)) => {
                        outcome = Err(e);
                        break;
                    }
                    Err(e) => {
                        outcome = Err(e.to_string());
                        break;
                    }
                }
            }
            *output.lock().unwrap() =
                Some(outcome.map_err(|e| format!("phase {phase}, position={position:?}: {e}")));
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("result")
        .expect("Sender file drop");
}

#[test]
#[ignore = "requires isolated X11 and a local PTY"]
fn escape_in_sender_editor_cancels_remaining_rounds() {
    use gpui::{InputEvent, Keystroke};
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
            let mut phase = 0;
            let mut start = None;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..120 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if phase == 2 {
                    let r = app.update_window(handle.into(), |_, window, cx| {
                        window.dispatch_event(
                            KeyDownEvent {
                                keystroke: Keystroke::parse("escape").unwrap(),
                                is_held: false,
                                prefer_character_input: false,
                            }
                            .to_platform_input(),
                            cx,
                        );
                    });
                    if let Err(e) = r {
                        outcome = Err(e.to_string());
                        break;
                    }
                    start = Some(Instant::now());
                    phase = 3;
                    continue;
                }
                let r = handle.update(app, |wb, _window, cx| -> Result<bool, String> {
                    let view = wb.tabs[0].primary_view.clone();
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            wb.sender_panel.update(cx, |panel, pcx| {
                                panel.state_mut().buffer = "printf 'ESC_%s\\n' ONCE".into();
                                panel.state_mut().repeat_count = 2;
                                panel.state_mut().line_interval_ms = 1300;
                                panel.activate_editor(pcx);
                            });
                            wb.dispatch_sender(cx);
                            phase = 1;
                        }
                        1 if count(&view, "ESC_ONCE", cx) == 1 => {
                            phase = 2;
                        }
                        3 if start.unwrap().elapsed() > Duration::from_millis(1500) => {
                            if wb.sender_state(cx).is_running || count(&view, "ESC_ONCE", cx) != 1 {
                                return Err("Escape failed to stop remaining rounds".into());
                            }
                            view.read(cx).session.shutdown();
                            return Ok(true);
                        }
                        _ => {}
                    }
                    Ok(false)
                });
                match r {
                    Ok(Ok(true)) => {
                        outcome = Ok(());
                        break;
                    }
                    Ok(Ok(false)) => {}
                    Ok(Err(e)) => {
                        outcome = Err(e);
                        break;
                    }
                    Err(e) => {
                        outcome = Err(e.to_string());
                        break;
                    }
                }
            }
            *output.lock().unwrap() = Some(outcome.map_err(|e| format!("phase {phase}: {e}")));
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("result")
        .expect("Sender Escape");
}

#[test]
#[ignore = "requires disposable OpenSSH, ssh-agent and isolated X11"]
fn sender_broadcasts_to_local_and_real_ssh_and_stops_on_reconnect() {
    let port: u16 = std::env::var("METROTERM_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
    run_gui_phases(
        200,
        Duration::from_millis(100),
        |_| {},
        WindowOptions {
            show: true,
            ..Default::default()
        },
        |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
        0u32,
        "timed out".to_owned(),
        Some(Box::new(|phase| *phase)),
        move |phase, app, handle| {
            let mut start = None;

            update_workbench(handle, app, |wb, window, cx| -> Result<bool, String> {
                match *phase {
                    0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                        let mut p = ConnectionProfile::local_default();
                        p.transport = TransportKind::Ssh;
                        p.host = "127.0.0.1".into();
                        p.port = port;
                        p.username = username.clone();
                        wb.spawn_tab_from_profile(p, cx);
                        *phase = 1;
                    }
                    1 if wb.ssh_prompt.is_some() => {
                        wb.respond_ssh_prompt(true, window, cx);
                        *phase = 2;
                    }
                    2 if wb.tabs.len() == 2
                        && wb.tabs[1].primary_view.read(cx).session.is_alive() =>
                    {
                        wb.sender_update(cx, |panel| {
                            panel.state_mut().target_mode = SenderTargetMode::All
                        });
                        wb.sender_update(cx, |panel| {
                            panel.state_mut().buffer = "printf 'MIXED_%s\\n' PASS".into()
                        });
                        wb.sender_update(cx, |panel| panel.state_mut().repeat_count = 1);
                        wb.dispatch_sender(cx);
                        *phase = 3;
                    }
                    3 if !wb.sender_state(cx).is_running
                        && wb
                            .tabs
                            .iter()
                            .all(|tab| count(&tab.primary_view, "MIXED_PASS", cx) == 1) =>
                    {
                        wb.sender_update(cx, |panel| {
                            panel.state_mut().buffer = "printf 'RECONNECT_%s\\n' ONCE".into()
                        });
                        wb.sender_update(cx, |panel| panel.state_mut().repeat_count = 2);
                        wb.sender_update(cx, |panel| panel.state_mut().line_interval_ms = 1300);
                        wb.dispatch_sender(cx);
                        *phase = 4;
                    }
                    4 if wb
                        .tabs
                        .iter()
                        .all(|tab| count(&tab.primary_view, "RECONNECT_ONCE", cx) == 1) =>
                    {
                        wb.tabs[1].primary_view.read(cx).session.reconnect();
                        start = Some(Instant::now());
                        *phase = 5;
                    }
                    5 if start.unwrap().elapsed() > Duration::from_millis(1600)
                        && wb.tabs[1].primary_view.read(cx).session.is_alive() =>
                    {
                        if wb.sender_state(cx).is_running
                            || wb
                                .tabs
                                .iter()
                                .any(|tab| count(&tab.primary_view, "RECONNECT_ONCE", cx) != 1)
                        {
                            return Err("delayed broadcast survived SSH reconnect".into());
                        }
                        for tab in &wb.tabs {
                            tab.primary_view.read(cx).session.shutdown();
                        }
                        return Ok(true);
                    }
                    _ => {}
                }
                Ok(false)
            })
        },
        None,
    )
    .expect("Sender SSH and local");
}

#[test]
#[ignore = "requires isolated X11, a window manager and xdotool"]
fn sender_number_wheel_only_changes_focused_field() {
    run_gui_phases(
        150,
        Duration::from_millis(100),
        |_| {},
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(30.0), px(30.0)),
                size(px(1100.0), px(800.0)),
            ))),
            show: true,
            ..Default::default()
        },
        |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
        0u32,
        "sender number wheel timed out".to_owned(),
        Some(Box::new(|phase| *phase)),
        move |phase, app, handle| {
            let mut ticks = 0;

            update_workbench(handle, app, |wb, window, cx| -> Result<bool, String> {
                let click = |x: f32, y: f32, button: &str| -> Result<(), String> {
                    let origin = window.bounds().origin;
                    let p = origin + point(px(x), px(y));
                    if std::process::Command::new("xdotool")
                        .args([
                            "mousemove",
                            "--sync",
                            &f32::from(p.x).round().to_string(),
                            &f32::from(p.y).round().to_string(),
                            "click",
                            button,
                        ])
                        .status()
                        .map_err(|e| e.to_string())?
                        .success()
                    {
                        Ok(())
                    } else {
                        Err("xdotool failed".into())
                    }
                };
                let (count, interval) = {
                    let bounds = wb.sender_state(cx).number_bounds();
                    (bounds[0], bounds[1])
                };
                let count_point = count.map(|b| b.center()).unwrap_or_default();
                let interval_point = interval.map(|b| b.center()).unwrap_or_default();
                match *phase {
                    0 if wb.tabs[0].primary_view.read(cx).session.is_alive()
                        && count.is_some()
                        && interval.is_some() =>
                    {
                        ticks += 1;
                        if ticks >= 10 {
                            click(f32::from(count_point.x), f32::from(count_point.y), "4")?;
                            *phase = 1;
                        }
                    }
                    1 => {
                        if wb.sender_state(cx).repeat_count != 1
                            || wb.sender_panel.read(cx).active_field()
                                == ActiveField::Number(NumberField::Count)
                        {
                            return Err("unfocused wheel changed or focused sender count".into());
                        }
                        click(f32::from(count_point.x), f32::from(count_point.y), "1")?;
                        *phase = 2;
                    }
                    2 => {
                        if wb.sender_panel.read(cx).active_field()
                            != ActiveField::Number(NumberField::Count)
                        {
                            return Err(format!("count was not focused: {:?}", wb.active_input));
                        }
                        click(f32::from(count_point.x), f32::from(count_point.y), "4")?;
                        *phase = 3;
                    }
                    3 => {
                        if wb.sender_state(cx).repeat_count != 2 {
                            return Err(format!(
                                "focused count did not step: {}",
                                wb.sender_state(cx).repeat_count
                            ));
                        }
                        click(
                            f32::from(interval_point.x),
                            f32::from(interval_point.y),
                            "4",
                        )?;
                        *phase = 4;
                    }
                    4 => {
                        if wb.sender_state(cx).line_interval_ms != 1000
                            || wb.sender_state(cx).repeat_count != 2
                            || wb.sender_panel.read(cx).active_field()
                                != ActiveField::Number(NumberField::Count)
                        {
                            return Err(
                                "wheel over a different unfocused number changed state".into()
                            );
                        }
                        wb.sender_update(cx, |panel| panel.state_mut().line_interval_ms = 2_300);
                        cx.notify();
                        click(
                            f32::from(interval_point.x),
                            f32::from(interval_point.y),
                            "1",
                        )?;
                        *phase = 5;
                    }
                    5 => {
                        if wb.active_input != ActiveTextInput::NumberField("sender-interval") {
                            return Err("line interval was not focused".into());
                        }
                        let ok = std::process::Command::new("xdotool")
                            .args(["key", "ctrl+a", "type", "0.10"])
                            .status()
                            .map_err(|e| e.to_string())?
                            .success();
                        if !ok {
                            return Err("line interval typing failed".into());
                        }
                        if !std::process::Command::new("xdotool")
                            .args(["key", "Return"])
                            .status()
                            .map_err(|e| e.to_string())?
                            .success()
                        {
                            return Err("interval commit failed".into());
                        }
                        *phase = 6;
                    }
                    6 => {
                        if wb.sender_state(cx).line_interval_ms != 1_000 {
                            return Err(format!(
                                "line minimum not applied: {}",
                                wb.sender_state(cx).line_interval_ms
                            ));
                        }
                        wb.sender_update(cx, |panel| {
                            panel.state_mut().granularity = SendGranularity::Char
                        });
                        wb.sender_update(cx, |panel| panel.state_mut().char_interval_ms = 120);
                        cx.notify();
                        click(
                            f32::from(interval_point.x),
                            f32::from(interval_point.y),
                            "1",
                        )?;
                        *phase = 7;
                    }
                    7 => {
                        if wb.active_input != ActiveTextInput::NumberField("sender-interval") {
                            return Err("char interval was not focused".into());
                        }
                        let ok = std::process::Command::new("xdotool")
                            .args(["key", "ctrl+a", "type", "10"])
                            .status()
                            .map_err(|e| e.to_string())?
                            .success();
                        if !ok {
                            return Err("char interval typing failed".into());
                        }
                        if !std::process::Command::new("xdotool")
                            .args(["key", "Return"])
                            .status()
                            .map_err(|e| e.to_string())?
                            .success()
                        {
                            return Err("interval commit failed".into());
                        }
                        *phase = 8;
                    }
                    8 => {
                        if wb.sender_state(cx).char_interval_ms != 50 {
                            return Err(format!(
                                "char minimum not applied: {}",
                                wb.sender_state(cx).char_interval_ms
                            ));
                        }
                        return Ok(true);
                    }
                    _ => {}
                }
                Ok(false)
            })
        },
        None,
    )
    .expect("sender number wheel focus");
}
