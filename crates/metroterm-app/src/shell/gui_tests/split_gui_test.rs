//! Linux X11 regression for tmux-like pane shortcuts using real local PTYs.
use super::*;
use gpui::{InputEvent, Keystroke};
use std::sync::{Arc, Mutex};

fn key(window: &mut Window, cx: &mut App, name: &'static str, text: Option<&str>) {
    let mut keystroke = Keystroke::parse(name).expect("test key");
    keystroke.key_char = text.map(str::to_owned);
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

#[test]
#[ignore = "requires isolated X11 and real local PTYs"]
fn split_shortcuts_preserve_sessions_and_reject_unknown_keys() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        crate::actions::register_keybindings(app);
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
            let mut first = String::new();
            let mut second = String::new();
            let mut third = String::new();
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..200 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let (views, active, leaves, ratio, dialog, pending_close) = handle
                    .update(app, |wb, _, cx| {
                        let views = wb
                            .tabs
                            .iter()
                            .map(|t| (t.id.clone(), t.primary_view.clone()))
                            .collect::<Vec<_>>();
                        let active = wb.tabs.get(wb.active_tab_idx).map(|t| t.id.clone());
                        let mut leaves = Vec::new();
                        let ratio = match &wb.terminal_split {
                            Some(t) => {
                                t.leaves(&mut leaves);
                                if let TerminalSplit::Branch { ratio, .. } = t {
                                    Some(*ratio)
                                } else {
                                    None
                                }
                            }
                            None => None,
                        };
                        let dialog = matches!(wb.window_dialog, Some(WindowDialog::CloseTabs));
                        let _ = cx;
                        (
                            views,
                            active,
                            leaves,
                            ratio,
                            dialog,
                            wb.pending_close_tabs.clone(),
                        )
                    })
                    .unwrap();
                if (phase == 11 || phase == 15) && dialog {
                    if phase == 15
                        && (pending_close.len() != 2
                            || !pending_close.contains(&second)
                            || !pending_close.contains(&third))
                    {
                        outcome = Err(format!("wrong close pane targets: {pending_close:?}"));
                        break;
                    }
                    let confirmation = app.update(|cx| {
                        cx.windows().into_iter().find_map(|h| {
                            h.downcast::<crate::shell::dialogs::confirm::NativeCloseConfirmation>()
                        })
                    });
                    if let Some(confirmation) = confirmation {
                        app.update_window(confirmation.into(), |_, window, cx| {
                            key(window, cx, "escape", None)
                        })
                        .unwrap();
                        phase = if phase == 11 { 12 } else { 16 };
                    }
                    continue;
                }
                let step =
                    app.update_window(handle.into(), |_, window, cx| -> Result<bool, String> {
                        match phase {
                            0 if views[0].1.read(cx).session.is_alive() => {
                                first = views[0].0.clone();
                                views[0]
                                    .1
                                    .read(cx)
                                    .session
                                    .send_raw(b"printf 'FIRST_%s\\n' PTYMARK\n".to_vec());
                                window.focus(&views[0].1.read(cx).focus_handle.clone(), cx);
                                key(window, cx, "ctrl-b", None);
                                key(window, cx, "percent", Some("%"));
                                phase = 1;
                            }
                            1 if views.len() == 2 && views[1].1.read(cx).session.is_alive() => {
                                second = views[1].0.clone();
                                if leaves != [first.clone(), second.clone()] {
                                    return Err(format!("unexpected split: {leaves:?}"));
                                }
                                views[1]
                                    .1
                                    .read(cx)
                                    .session
                                    .send_raw(b"printf 'SECOND_%s\\n' PTYMARK\n".to_vec());
                                key(window, cx, "ctrl-b", None);
                                key(window, cx, "ctrl-left", None);
                                phase = 2;
                            }
                            2 if ratio.is_some_and(|r| (r - 0.47).abs() < 0.001) => {
                                key(window, cx, "ctrl-left", None);
                                phase = 3;
                            }
                            3 if ratio.is_some_and(|r| (r - 0.44).abs() < 0.001) => {
                                window.dispatch_event(
                                    gpui::ModifiersChangedEvent::default().to_platform_input(),
                                    cx,
                                );
                                key(window, cx, "ctrl-left", None);
                                phase = 4;
                            }
                            4 => {
                                if !ratio.is_some_and(|r| (r - 0.44).abs() < 0.001) {
                                    return Err(format!(
                                        "resize repeated after release: {ratio:?}"
                                    ));
                                }
                                key(window, cx, "ctrl-b", None);
                                key(window, cx, "left", None);
                                phase = 5;
                            }
                            5 if active.as_deref() == Some(first.as_str()) => {
                                key(window, cx, "ctrl-b", None);
                                key(window, cx, "}", Some("}"));
                                phase = 6;
                            }
                            6 if leaves == [second.clone(), first.clone()] => {
                                key(window, cx, "ctrl-b", None);
                                key(window, cx, ";", Some(";"));
                                phase = 7;
                            }
                            7 if active.as_deref() == Some(second.as_str()) => {
                                key(window, cx, "ctrl-b", None);
                                key(window, cx, "c", Some("c"));
                                phase = 8;
                            }
                            8 if views.len() == 3 && views[2].1.read(cx).session.is_alive() => {
                                third = views[2].0.clone();
                                key(window, cx, "ctrl-pageup", None);
                                phase = 9;
                            }
                            9 if active.as_deref() == Some(second.as_str()) => {
                                key(window, cx, "ctrl-b", None);
                                key(window, cx, "1", Some("1"));
                                phase = 10;
                            }
                            10 if active.as_deref() == Some(third.as_str()) => {
                                key(window, cx, "ctrl-b", None);
                                key(window, cx, "&", Some("&"));
                                phase = 11;
                            }
                            12 if !dialog => {
                                if views.len() != 3
                                    || views.iter().any(|(_, v)| !v.read(cx).session.is_alive())
                                {
                                    return Err("cancelled close lost a PTY".into());
                                }
                                key(window, cx, "ctrl-u", None);
                                key(window, cx, "ctrl-b", None);
                                key(window, cx, "q", Some("q"));
                                phase = 13;
                            }
                            13 => {
                                let view = views
                                    .iter()
                                    .find(|(id, _)| id == &third)
                                    .ok_or("missing third")?;
                                if view
                                    .1
                                    .read(cx)
                                    .snapshot
                                    .rows
                                    .iter()
                                    .any(|r| r.text.trim_end().ends_with('q'))
                                {
                                    if !views
                                        .iter()
                                        .find(|(id, _)| id == &first)
                                        .unwrap()
                                        .1
                                        .read(cx)
                                        .snapshot
                                        .rows
                                        .iter()
                                        .any(|r| r.text.contains("FIRST_PTYMARK"))
                                    {
                                        return Err("first PTY output disappeared".into());
                                    }
                                    if !views
                                        .iter()
                                        .find(|(id, _)| id == &second)
                                        .unwrap()
                                        .1
                                        .read(cx)
                                        .snapshot
                                        .rows
                                        .iter()
                                        .any(|r| r.text.contains("SECOND_PTYMARK"))
                                    {
                                        return Err("second PTY output disappeared".into());
                                    }
                                    key(window, cx, "ctrl-u", None);
                                    key(window, cx, "ctrl-b", None);
                                    key(window, cx, "shift-x", Some("X"));
                                    phase = 14;
                                }
                            }
                            14 => {
                                if dialog {
                                    return Err("uppercase unbound key opened close dialog".into());
                                }
                                let view = views
                                    .iter()
                                    .find(|(id, _)| id == &third)
                                    .ok_or("missing third")?;
                                if view
                                    .1
                                    .read(cx)
                                    .snapshot
                                    .rows
                                    .iter()
                                    .any(|r| r.text.trim_end().ends_with('X'))
                                {
                                    key(window, cx, "ctrl-u", None);
                                    key(window, cx, "ctrl-b", None);
                                    key(window, cx, "x", Some("x"));
                                    phase = 15;
                                }
                            }
                            16 if !dialog => {
                                if views.iter().any(|(_, v)| !v.read(cx).session.is_alive()) {
                                    return Err("pane-close cancel killed a PTY".into());
                                }
                                for (_, v) in &views {
                                    v.read(cx).session.shutdown();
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
                    Ok(Err(e)) => {
                        outcome = Err(format!("phase {phase}: {e}"));
                        break;
                    }
                    Err(e) => {
                        outcome = Err(e.to_string());
                        break;
                    }
                }
            }
            if outcome.is_err() {
                outcome = Err(format!("phase {phase}: {}", outcome.unwrap_err()));
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("split shortcuts GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and real local PTYs"]
fn dragging_tab_between_panes_keeps_the_pty_alive() {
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
            let mut first = String::new();
            let mut second = String::new();
            let mut source = point(px(0.0), px(0.0));
            let mut target = source;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if (2..=4).contains(&phase) {
                    let r = app.update_window(handle.into(), |_, window, cx| match phase {
                        2 => {
                            window.dispatch_event(
                                MouseDownEvent {
                                    button: MouseButton::Left,
                                    position: source,
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        }
                        3 => {
                            window.dispatch_event(
                                gpui::MouseMoveEvent {
                                    position: point(source.x + px(18.0), source.y),
                                    pressed_button: Some(MouseButton::Left),
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        }
                        4 => {
                            window.dispatch_event(
                                gpui::MouseMoveEvent {
                                    position: target,
                                    pressed_button: Some(MouseButton::Left),
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                            window.dispatch_event(
                                MouseUpEvent {
                                    button: MouseButton::Left,
                                    position: target,
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        }
                        _ => {}
                    });
                    if let Err(e) = r {
                        outcome = Err(e.to_string());
                        break;
                    }
                    phase += 1;
                    continue;
                }
                let step = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            first = wb.tabs[0].id.clone();
                            wb.tabs[0]
                                .primary_view
                                .read(cx)
                                .session
                                .send_raw(b"printf 'DRAG_%s\\n' ALIVE\n".to_vec());
                            wb.split_terminal(false, window, cx);
                            phase = 1;
                        }
                        1 if wb.tabs.len() == 2
                            && wb.tabs[1].primary_view.read(cx).session.is_alive() =>
                        {
                            second = wb.tabs[1].id.clone();
                            let map = wb.terminal_split_bounds.borrow();
                            if let (Some(left), Some(right)) = (map.get(&2), map.get(&3)) {
                                source = left.origin + point(px(40.0), px(14.0));
                                target = right.origin + point(px(40.0), px(14.0));
                                phase = 2;
                            }
                        }
                        5 => {
                            let group = wb
                                .terminal_split
                                .as_ref()
                                .and_then(|tree| tree.group(&second));
                            if group.as_ref() == Some(&vec![first.clone(), second.clone()]) {
                                if wb.tabs.len() != 2
                                    || wb
                                        .tabs
                                        .iter()
                                        .any(|t| !t.primary_view.read(cx).session.is_alive())
                                {
                                    return Err("drag lost a session".into());
                                }
                                if !wb.tabs[0]
                                    .primary_view
                                    .read(cx)
                                    .snapshot
                                    .rows
                                    .iter()
                                    .any(|r| r.text.contains("DRAG_ALIVE"))
                                {
                                    return Err("drag lost output".into());
                                }
                                for t in &wb.tabs {
                                    t.primary_view.read(cx).session.shutdown();
                                }
                                return Ok(true);
                            }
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
                    Ok(Err(e)) => {
                        outcome = Err(format!("phase {phase}: {e}"));
                        break;
                    }
                    Err(e) => {
                        outcome = Err(e.to_string());
                        break;
                    }
                }
            }
            if outcome.is_err() {
                outcome = Err(format!("phase {phase}: {}", outcome.unwrap_err()));
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("tab drag GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and real local PTYs; run restore test in a new process with same HOME"]
fn save_split_groups_for_restart() {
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
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let r = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if !wb.tabs.is_empty()
                            && wb.tabs[0].primary_view.read(cx).session.is_alive() =>
                        {
                            wb.split_terminal(false, window, cx);
                            phase = 1;
                        }
                        1 if wb.tabs.len() == 2
                            && wb.tabs[1].primary_view.read(cx).session.is_alive() =>
                        {
                            let profile = wb.tabs[1].profile.clone();
                            wb.spawn_tab_from_profile(profile, cx);
                            phase = 2;
                        }
                        2 if wb.tabs.len() == 3
                            && wb.tabs[2].primary_view.read(cx).session.is_alive() =>
                        {
                            for (i, tab) in wb.tabs.iter_mut().enumerate() {
                                tab.title = format!("PERSIST_{i}");
                            }
                            let a = wb.tabs[0].id.clone();
                            let b = wb.tabs[1].id.clone();
                            let c = wb.tabs[2].id.clone();
                            let tree = wb.terminal_split.as_mut().ok_or("missing tree")?;
                            if let TerminalSplit::Branch { ratio, .. } = tree {
                                *ratio = 0.63;
                            } else {
                                return Err("expected branch".into());
                            }
                            if !tree.swap_panes(&a, &b) || !tree.move_tab(&c, &b, true) {
                                return Err("cannot configure tree".into());
                            }
                            wb.activate_terminal_tab(2);
                            wb.persist_workspaces();
                            let path = Workbench::persistence_path().ok_or("no config path")?;
                            if !path.exists() {
                                return Err("layout was not saved".into());
                            }
                            for tab in &wb.tabs {
                                tab.primary_view.read(cx).session.shutdown();
                            }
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
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("save split GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and real local PTYs; follows save_split_groups_for_restart in a new process"]
fn restore_split_groups_in_new_process() {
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
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let r = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    if wb.tabs.len() != 3
                        || wb
                            .tabs
                            .iter()
                            .any(|t| !t.primary_view.read(cx).session.is_alive())
                    {
                        return Ok(false);
                    }
                    if phase == 0 {
                        let tree = wb.terminal_split.as_ref().ok_or("missing restored split")?;
                        let ratio = if let TerminalSplit::Branch { ratio, .. } = tree {
                            *ratio
                        } else {
                            return Err("split lost on restart".into());
                        };
                        if (ratio - 0.63).abs() > 0.001 {
                            return Err(format!("wrong restored ratio {ratio}"));
                        }
                        let mut leaves = Vec::new();
                        tree.leaves(&mut leaves);
                        let titles = |ids: Vec<String>| {
                            ids.iter()
                                .map(|id| {
                                    wb.tabs.iter().find(|t| &t.id == id).unwrap().title.clone()
                                })
                                .collect::<Vec<_>>()
                        };
                        if titles(leaves.clone()) != ["PERSIST_2", "PERSIST_0"] {
                            return Err(format!("wrong pane order: {:?}", titles(leaves)));
                        }
                        let id2 = wb
                            .tabs
                            .iter()
                            .find(|t| t.title == "PERSIST_2")
                            .unwrap()
                            .id
                            .clone();
                        if titles(tree.group(&id2).unwrap()) != ["PERSIST_2", "PERSIST_1"] {
                            return Err("wrong restored tab order".into());
                        }
                        if wb.tabs[wb.active_tab_idx].title != "PERSIST_2" {
                            return Err("wrong restored active tab".into());
                        }
                        wb.tabs[wb.active_tab_idx]
                            .primary_view
                            .read(cx)
                            .session
                            .send_raw(b"printf 'RESTORED_%s\\n' PTY\n".to_vec());
                        phase = 1;
                    } else if wb.tabs[wb.active_tab_idx]
                        .primary_view
                        .read(cx)
                        .snapshot
                        .rows
                        .iter()
                        .any(|r| r.text.contains("RESTORED_PTY"))
                    {
                        for tab in &wb.tabs {
                            tab.primary_view.read(cx).session.shutdown();
                        }
                        return Ok(true);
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
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("restore split GUI regression");
}

#[test]
#[ignore = "requires disposable OpenSSH, ssh-agent and isolated X11"]
fn moving_ssh_tab_between_panes_preserves_live_connection() {
    let port: u16 = std::env::var("METROTERM_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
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
            let mut remote_id = String::new();
            let mut entity = None;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..200 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let r = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 => {
                            let mut profile = ConnectionProfile::local_default();
                            profile.transport = TransportKind::Ssh;
                            profile.host = "127.0.0.1".into();
                            profile.port = port;
                            profile.username = username.clone();
                            wb.spawn_tab_from_profile(profile, cx);
                            remote_id = wb.tabs.last().ok_or("missing SSH tab")?.id.clone();
                            entity = Some(wb.tabs.last().unwrap().primary_view.entity_id());
                            phase = 1;
                        }
                        1 if wb.ssh_prompt.is_some() => {
                            wb.respond_ssh_prompt(true, window, cx);
                            phase = 2;
                        }
                        2 if wb
                            .tabs
                            .last()
                            .is_some_and(|t| t.primary_view.read(cx).session.is_alive()) =>
                        {
                            wb.tabs
                                .last()
                                .unwrap()
                                .primary_view
                                .read(cx)
                                .session
                                .send_raw(b"printf 'SSHBEFORE_%s\\n' MOVE\n".to_vec());
                            phase = 3;
                        }
                        3 => {
                            let tab = wb
                                .tabs
                                .iter()
                                .find(|t| t.id == remote_id)
                                .ok_or("SSH tab missing")?;
                            if tab
                                .primary_view
                                .read(cx)
                                .snapshot
                                .rows
                                .iter()
                                .any(|r| r.text.contains("SSHBEFORE_MOVE"))
                            {
                                wb.move_tab_to_new_pane(&remote_id, window, cx);
                                let other = wb.tabs[0].id.clone();
                                if !wb
                                    .terminal_split
                                    .as_mut()
                                    .is_some_and(|tree| tree.swap_panes(&remote_id, &other))
                                {
                                    return Err("could not swap panes".into());
                                }
                                let tab = wb.tabs.iter().find(|t| t.id == remote_id).unwrap();
                                if Some(tab.primary_view.entity_id()) != entity
                                    || !tab.primary_view.read(cx).session.is_alive()
                                {
                                    return Err("SSH entity replaced or disconnected".into());
                                }
                                tab.primary_view
                                    .read(cx)
                                    .session
                                    .send_raw(b"printf 'SSHAFTER_%s\\n' MOVE\n".to_vec());
                                phase = 4;
                            }
                        }
                        4 => {
                            let tab = wb
                                .tabs
                                .iter()
                                .find(|t| t.id == remote_id)
                                .ok_or("SSH tab missing")?;
                            if tab
                                .primary_view
                                .read(cx)
                                .snapshot
                                .rows
                                .iter()
                                .any(|r| r.text.contains("SSHAFTER_MOVE"))
                            {
                                if Some(tab.primary_view.entity_id()) != entity
                                    || !tab.primary_view.read(cx).session.is_alive()
                                {
                                    return Err("SSH connection changed".into());
                                }
                                wb.new_window(window, cx);
                                wb.switch_window(0, window, cx);
                                let drag = TerminalTabDrag {
                                    id: remote_id.clone(),
                                    workspace: 0,
                                    label: "SSH".into(),
                                    icon: IconName::Server,
                                    ui: wb.theme.ui,
                                    cursor_offset: point(px(0.0), px(0.0)),
                                };
                                wb.move_tab_to_workspace(&drag, 1, window, cx);
                                if wb.tabs.iter().any(|t| t.id == remote_id) {
                                    return Err("SSH transfer rejected".into());
                                }
                                wb.switch_window(1, window, cx);
                                let tab = wb
                                    .tabs
                                    .iter()
                                    .find(|t| t.id == remote_id)
                                    .ok_or("SSH missing after workspace transfer")?;
                                if Some(tab.primary_view.entity_id()) != entity
                                    || !tab.primary_view.read(cx).session.is_alive()
                                {
                                    return Err("SSH transfer replaced connection".into());
                                }
                                tab.primary_view
                                    .read(cx)
                                    .session
                                    .send_raw(b"printf 'SSHWORKSPACE_%s\\n' ALIVE\n".to_vec());
                                phase = 5;
                            }
                        }
                        5 => {
                            let tab = wb
                                .tabs
                                .iter()
                                .find(|t| t.id == remote_id)
                                .ok_or("SSH missing after transfer")?;
                            if tab
                                .primary_view
                                .read(cx)
                                .snapshot
                                .rows
                                .iter()
                                .any(|r| r.text.contains("SSHWORKSPACE_ALIVE"))
                            {
                                if Some(tab.primary_view.entity_id()) != entity
                                    || !tab.primary_view.read(cx).session.is_alive()
                                {
                                    return Err("SSH stopped after transfer".into());
                                }
                                for tab in &wb.tabs {
                                    tab.primary_view.read(cx).session.shutdown();
                                }
                                for work in &wb.windows {
                                    if let Some(state) = &work.state {
                                        for tab in &state.tabs {
                                            tab.primary_view.read(cx).session.shutdown();
                                        }
                                    }
                                }
                                return Ok(true);
                            }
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
                        outcome = Err(format!("phase {phase}: {e}"));
                        break;
                    }
                    Err(e) => {
                        outcome = Err(e.to_string());
                        break;
                    }
                }
            }
            if outcome.is_err() {
                outcome = Err(format!("phase {phase}: {}", outcome.unwrap_err()));
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("SSH pane move GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and a local shell"]
fn shortcut_prefix_times_out_and_next_key_reaches_pty() {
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
            let mut started = None;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..100 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let (view, pending) = handle
                    .update(app, |wb, _, _| {
                        (
                            wb.tabs[0].primary_view.clone(),
                            wb.tmux_prefix.pending.is_some(),
                        )
                    })
                    .unwrap();
                let r = app.update_window(handle.into(), |_, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            window.focus(&view.read(cx).focus_handle.clone(), cx);
                            key(window, cx, "ctrl-b", None);
                            started = Some(Instant::now());
                            phase = 1;
                        }
                        1 if pending => {
                            phase = 2;
                        }
                        2 if !pending => {
                            if started.unwrap().elapsed() < Duration::from_millis(2800) {
                                return Err("prefix expired too early".into());
                            }
                            key(window, cx, "q", Some("q"));
                            phase = 3;
                        }
                        3 if view
                            .read(cx)
                            .snapshot
                            .rows
                            .iter()
                            .any(|r| r.text.trim_end().ends_with('q')) =>
                        {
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
            if outcome.is_err() {
                outcome = Err(format!("phase {phase}: {}", outcome.unwrap_err()));
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("prefix timeout GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and real local PTYs"]
fn dragging_in_sessions_list_reorders_without_changing_active_session() {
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
            let mut first = String::new();
            let mut second = String::new();
            let mut source = point(px(0.0), px(0.0));
            let mut target = source;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if (2..=4).contains(&phase) {
                    let r = app.update_window(handle.into(), |_, window, cx| match phase {
                        2 => {
                            window.dispatch_event(
                                MouseDownEvent {
                                    button: MouseButton::Left,
                                    position: source,
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        }
                        3 => {
                            window.dispatch_event(
                                gpui::MouseMoveEvent {
                                    position: point(source.x + px(18.0), source.y),
                                    pressed_button: Some(MouseButton::Left),
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        }
                        4 => {
                            window.dispatch_event(
                                gpui::MouseMoveEvent {
                                    position: target,
                                    pressed_button: Some(MouseButton::Left),
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                            window.dispatch_event(
                                MouseUpEvent {
                                    button: MouseButton::Left,
                                    position: target,
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        }
                        _ => {}
                    });
                    if let Err(e) = r {
                        outcome = Err(e.to_string());
                        break;
                    }
                    phase += 1;
                    continue;
                }
                let r = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            first = wb.tabs[0].id.clone();
                            let p = wb.tabs[0].profile.clone();
                            wb.spawn_tab_from_profile(p, cx);
                            phase = 1;
                        }
                        1 if wb.tabs.len() == 2
                            && wb.tabs[1].primary_view.read(cx).session.is_alive() =>
                        {
                            second = wb.tabs[1].id.clone();
                            if let Some(b) = wb
                                .pane_settings_bounds
                                .borrow()
                                .get(&(DockZone::Left, 0))
                                .copied()
                            {
                                let pane_y = b.origin.y / px(1.0) + 11.5
                                    - wb.theme.metrics.pane_title_height / 2.0;
                                let row_y = pane_y
                                    + wb.theme.metrics.pane_title_height
                                    + 39.0
                                    + 24.0
                                    + 14.0;
                                let row_x = b.origin.x / px(1.0) - 160.0;
                                target = point(px(row_x), px(row_y));
                                source = point(px(row_x), px(row_y + 28.0));
                                phase = 2;
                            }
                        }
                        5 if wb.tabs.iter().map(|t| t.id.as_str()).collect::<Vec<_>>()
                            == [second.as_str(), first.as_str()] =>
                        {
                            if wb.tabs[wb.active_tab_idx].id != second {
                                return Err("active session changed".into());
                            }
                            if wb
                                .terminal_split
                                .as_ref()
                                .and_then(|tree| tree.group(&second))
                                != Some(vec![second.clone(), first.clone()])
                            {
                                return Err("pane order differs from session order".into());
                            }
                            if wb
                                .tabs
                                .iter()
                                .any(|t| !t.primary_view.read(cx).session.is_alive())
                            {
                                return Err("reorder killed a PTY".into());
                            }
                            for t in &wb.tabs {
                                t.primary_view.read(cx).session.shutdown();
                            }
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
            if outcome.is_err() {
                outcome = Err(format!("phase {phase}: {}", outcome.unwrap_err()));
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("session-list drag GUI regression");
}

#[test]
#[ignore = "requires isolated X11, Python 3 and a local shell"]
fn double_prefix_delivers_control_b_to_running_program() {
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
            let script = r#"python3 - <<'PY'
import os, select, termios, tty
fd=os.open('/dev/tty',os.O_RDWR); old=termios.tcgetattr(fd); data=b''
try:
 tty.setraw(fd); os.write(fd,b'PREFIX_READY\r\n')
 if select.select([fd],[],[],6)[0]: data=os.read(fd,64)
finally:
 termios.tcsetattr(fd,termios.TCSADRAIN,old);os.close(fd)
print(('PREFIX_'+'BYTE_OK') if b'\x02' in data else ('PREFIX_'+'BYTE_FAIL:'+data.hex()))
PY
"#;
            let mut phase = 0;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..120 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let view = handle
                    .update(app, |wb, _, _| wb.tabs[0].primary_view.clone())
                    .unwrap();
                let r = app.update_window(handle.into(), |_, window, cx| -> Result<bool, String> {
                    let text = view
                        .read(cx)
                        .snapshot
                        .rows
                        .iter()
                        .map(|r| r.text.as_ref())
                        .collect::<Vec<_>>()
                        .join("\n");
                    match phase {
                        0 if view.read(cx).session.is_alive() => {
                            view.read(cx).session.send_raw(script.as_bytes().to_vec());
                            phase = 1;
                        }
                        1 if text.lines().any(|line| line.trim() == "PREFIX_READY") => {
                            window.focus(&view.read(cx).focus_handle.clone(), cx);
                            key(window, cx, "ctrl-b", None);
                            key(window, cx, "ctrl-b", None);
                            phase = 2;
                        }
                        2 if text.contains("PREFIX_BYTE_FAIL:") => return Err(text),
                        2 if text.contains("PREFIX_BYTE_OK") => {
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
            if outcome.is_err() {
                outcome = Err(format!("phase {phase}: {}", outcome.unwrap_err()));
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("double prefix GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and a real local PTY"]
fn shortcut_status_disappears_on_escape_and_completed_command() {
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
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let (view, pending, status) = handle
                    .update(app, |wb, _, _| {
                        (
                            wb.tabs[0].primary_view.clone(),
                            wb.tmux_prefix.pending.is_some(),
                            wb.status_message.clone(),
                        )
                    })
                    .unwrap();
                if phase == 9 && pending && status == "Ctrl+B" {
                    handle
                        .update(app, |wb, _, cx| {
                            wb.status_message = "newer message".into();
                            cx.notify();
                        })
                        .unwrap();
                }
                let step =
                    app.update_window(handle.into(), |_, window, cx| -> Result<bool, String> {
                        match phase {
                            0 if view.read(cx).session.is_alive() => {
                                window.focus(&view.read(cx).focus_handle.clone(), cx);
                                key(window, cx, "ctrl-b", None);
                                phase = 1;
                            }
                            1 if pending && status == "Ctrl+B" => {
                                key(window, cx, "escape", None);
                                phase = 2;
                            }
                            2 if !pending => {
                                if !status.is_empty() {
                                    return Err(format!("Escape left stale status: {status}"));
                                }
                                key(window, cx, "ctrl-b", None);
                                phase = 3;
                            }
                            3 if pending && status == "Ctrl+B" => {
                                key(window, cx, "z", Some("z"));
                                phase = 4;
                            }
                            4 if !pending => {
                                if !status.is_empty() {
                                    return Err(format!("command left stale status: {status}"));
                                }
                                key(window, cx, "ctrl-b", None);
                                phase = 5;
                            }
                            5 if pending && status == "Ctrl+B" => {
                                key(window, cx, "q", Some("q"));
                                phase = 6;
                            }
                            6 if !pending => {
                                if !status.is_empty() {
                                    return Err(format!("invalid key left stale status: {status}"));
                                }
                                key(window, cx, "ctrl-b", None);
                                phase = 7;
                            }
                            7 if pending && status == "Ctrl+B" => {
                                phase = 8;
                            }
                            8 if !pending => {
                                if !status.is_empty() {
                                    return Err(format!("timeout left stale status: {status}"));
                                }
                                key(window, cx, "ctrl-b", None);
                                phase = 9;
                            }
                            9 if pending && status == "Ctrl+B" => {
                                key(window, cx, "escape", None);
                                phase = 10;
                            }
                            10 if !pending => {
                                if status != "newer message" {
                                    return Err(format!("newer message lost: {status}"));
                                }
                                view.read(cx).session.shutdown();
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
                        outcome = Err(error);
                        break;
                    }
                    Err(error) => {
                        outcome = Err(error.to_string());
                        break;
                    }
                }
            }
            if let Err(error) = outcome {
                outcome = Err(format!("phase {phase}: {error}"));
            }
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("shortcut status regression");
}
