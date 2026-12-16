//! Linux/X11 interaction tests for independent workspaces and live sessions.
use super::*;
use gpui::InputEvent;
use std::sync::{Arc, Mutex};

#[test]
#[ignore = "requires isolated X11 and real local PTYs"]
fn drag_running_tab_to_workspace_keeps_the_same_pty() {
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
            let mut moved_id = String::new();
            let mut moved_entity = None;
            let mut source = point(px(0.0), px(0.0));
            let mut target = source;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..200 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if (3..=5).contains(&phase) {
                    let r = app.update_window(handle.into(), |_, window, cx| match phase {
                        3 => {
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
                        4 => {
                            window.dispatch_event(
                                MouseMoveEvent {
                                    position: point(source.x + px(18.0), source.y),
                                    pressed_button: Some(MouseButton::Left),
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        }
                        5 => {
                            window.dispatch_event(
                                MouseMoveEvent {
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
                let r = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            wb.new_window(window, cx);
                            phase = 1;
                        }
                        1 if wb
                            .tabs
                            .first()
                            .is_some_and(|t| t.primary_view.read(cx).session.is_alive()) =>
                        {
                            let tab = &wb.tabs[0];
                            moved_id = tab.id.clone();
                            moved_entity = Some(tab.primary_view.entity_id());
                            tab.primary_view
                                .read(cx)
                                .session
                                .send_raw(b"printf 'WSBEFORE_%s\\n' MOVE\n".to_vec());
                            phase = 2;
                        }
                        2 if wb.tabs[0]
                            .primary_view
                            .read(cx)
                            .snapshot
                            .rows
                            .iter()
                            .any(|r| r.text.contains("WSBEFORE_MOVE")) =>
                        {
                            let pane = wb.terminal_split_bounds.borrow().get(&1).copied();
                            let dest = wb.status_workspace_scroll.bounds_for_item(0);
                            if let (Some(pane), Some(dest)) = (pane, dest) {
                                source = pane.origin + point(px(35.0), px(14.0));
                                target = dest.origin
                                    + point(dest.size.width / 2.0, dest.size.height / 2.0);
                                phase = 3;
                            }
                        }
                        6 if wb.tabs.is_empty() => {
                            if wb.terminal_split.is_some() {
                                return Err("empty source retained a split".into());
                            }
                            let dest =
                                wb.windows[0].state.as_ref().ok_or("missing target state")?;
                            let moved = dest
                                .tabs
                                .iter()
                                .find(|t| t.id == moved_id)
                                .ok_or("missing moved tab")?;
                            if Some(moved.primary_view.entity_id()) != moved_entity
                                || !moved.primary_view.read(cx).session.is_alive()
                            {
                                return Err("PTY entity replaced or stopped".into());
                            }
                            if !moved
                                .primary_view
                                .read(cx)
                                .snapshot
                                .rows
                                .iter()
                                .any(|r| r.text.contains("WSBEFORE_MOVE"))
                            {
                                return Err("prior output lost".into());
                            }
                            if dest.tabs[dest.active_tab_idx].id != moved_id
                                || !dest
                                    .terminal_split
                                    .as_ref()
                                    .is_some_and(|t| t.contains(&moved_id))
                            {
                                return Err("target active tab/tree mismatch".into());
                            }
                            wb.switch_window(0, window, cx);
                            let moved = wb.tabs.iter().find(|t| t.id == moved_id).unwrap();
                            moved
                                .primary_view
                                .read(cx)
                                .session
                                .send_raw(b"printf 'WSAFTER_%s\\n' MOVE\n".to_vec());
                            phase = 7;
                        }
                        7 => {
                            let moved = wb
                                .tabs
                                .iter()
                                .find(|t| t.id == moved_id)
                                .ok_or("moved tab vanished")?;
                            if moved
                                .primary_view
                                .read(cx)
                                .snapshot
                                .rows
                                .iter()
                                .any(|r| r.text.contains("WSAFTER_MOVE"))
                            {
                                if Some(moved.primary_view.entity_id()) != moved_entity
                                    || !moved.primary_view.read(cx).session.is_alive()
                                {
                                    return Err("PTY changed after switch".into());
                                }
                                for tab in &wb.tabs {
                                    tab.primary_view.read(cx).session.shutdown();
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
                outcome = Err(format!(
                    "phase {phase}, source={source:?}, target={target:?}: {}",
                    outcome.unwrap_err()
                ));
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
        .expect("workspace drag GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and a local PTY"]
fn drag_panel_between_docks_keeps_workspaces_isolated() {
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
            let mut source = point(px(0.0), px(0.0));
            let mut target = source;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..160 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if (1..=3).contains(&phase) {
                    let r = app.update_window(handle.into(), |_, window, cx| match phase {
                        1 => {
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
                        2 => {
                            window.dispatch_event(
                                MouseMoveEvent {
                                    position: point(source.x + px(18.0), source.y),
                                    pressed_button: Some(MouseButton::Left),
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        }
                        3 => {
                            window.dispatch_event(
                                MouseMoveEvent {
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
                let r = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            let map = wb.pane_settings_bounds.borrow();
                            if let (Some(a), Some(b)) =
                                (map.get(&(DockZone::Left, 0)), map.get(&(DockZone::Left, 1)))
                            {
                                source = point(a.origin.x - px(215.0), a.origin.y + px(11.5));
                                target = point(b.origin.x - px(160.0), b.origin.y + px(11.5));
                                phase = 1;
                            }
                        }
                        4 if wb.dock_panes.find_view(DockPanelView::Explorer)
                            == Some((DockZone::Left, 1)) =>
                        {
                            if wb.dock_panes.left[0].active_tab != Some(DockPanelView::Sessions)
                                || wb.dock_panes.left[1].active_tab != Some(DockPanelView::Explorer)
                            {
                                return Err("wrong panel activation".into());
                            }
                            if !wb.tabs[0].primary_view.read(cx).session.is_alive() {
                                return Err("panel move killed terminal".into());
                            }
                            wb.new_window(window, cx);
                            if wb.dock_panes.find_view(DockPanelView::Explorer)
                                != Some((DockZone::Left, 0))
                            {
                                return Err("new workspace inherited moved panel".into());
                            }
                            wb.switch_window(0, window, cx);
                            if wb.dock_panes.find_view(DockPanelView::Explorer)
                                != Some((DockZone::Left, 1))
                            {
                                return Err("original panel state lost".into());
                            }
                            for t in &wb.tabs {
                                t.primary_view.read(cx).session.shutdown();
                            }
                            for w in &wb.windows {
                                if let Some(state) = &w.state {
                                    for t in &state.tabs {
                                        t.primary_view.read(cx).session.shutdown();
                                    }
                                }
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
                outcome = Err(format!(
                    "phase {phase}, source={source:?}, target={target:?}: {}",
                    outcome.unwrap_err()
                ));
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
        .expect("panel drag GUI regression");
}

/// Same-pane reorder must land at the drop position, not at the end of the
/// tab row (the strip's drop listener fires before the tabs' and used to
/// append unconditionally). Dragging `Sessions` before `Explorer` is the only
/// two-tab reorder that produces a different order than an append, so it
/// fails on the old always-append behavior.
#[test]
#[ignore = "requires isolated X11 and a local PTY"]
fn drag_panel_tab_within_pane_lands_at_the_drop_position() {
    use crate::shell::panels::DockTabDropTarget;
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
            let mut phase = 0usize;
            let mut origin = point(px(0.0), px(0.0));
            let mut probe_x = px(0.0);
            let mut sessions_x = px(0.0);
            let mut target_x = px(0.0);
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..240 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                match phase {
                    // Drag `Explorer` around to locate `Sessions` under the
                    // cursor, then drop the drag back on `Explorer` (a no-op).
                    1 => {
                        let r = app.update_window(handle.into(), |_, window, cx| {
                            window.dispatch_event(
                                MouseDownEvent {
                                    button: MouseButton::Left,
                                    position: origin,
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        });
                        if let Err(e) = r {
                            outcome = Err(e.to_string());
                            break;
                        }
                        phase = 2;
                    }
                    2 => {
                        let r = app.update_window(handle.into(), |_, window, cx| {
                            window.dispatch_event(
                                MouseMoveEvent {
                                    position: point(origin.x + px(18.0), origin.y),
                                    pressed_button: Some(MouseButton::Left),
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        });
                        if let Err(e) = r {
                            outcome = Err(e.to_string());
                            break;
                        }
                        phase = 3;
                    }
                    3 => {
                        let r = app.update_window(handle.into(), |_, window, cx| {
                            window.dispatch_event(
                                MouseMoveEvent {
                                    position: point(probe_x, origin.y),
                                    pressed_button: Some(MouseButton::Left),
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        });
                        if let Err(e) = r {
                            outcome = Err(e.to_string());
                            break;
                        }
                        phase = 4;
                    }
                    5 => {
                        let r = app.update_window(handle.into(), |_, window, cx| {
                            window.dispatch_event(
                                MouseMoveEvent {
                                    position: point(sessions_x, origin.y),
                                    pressed_button: Some(MouseButton::Left),
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        });
                        if let Err(e) = r {
                            outcome = Err(e.to_string());
                            break;
                        }
                        phase = 6;
                    }
                    7 => {
                        let r = app.update_window(handle.into(), |_, window, cx| {
                            window.dispatch_event(
                                MouseMoveEvent {
                                    position: point(probe_x, origin.y),
                                    pressed_button: Some(MouseButton::Left),
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        });
                        if let Err(e) = r {
                            outcome = Err(e.to_string());
                            break;
                        }
                        phase = 8;
                    }
                    9 => {
                        let r = app.update_window(handle.into(), |_, window, cx| {
                            window.dispatch_event(
                                MouseUpEvent {
                                    button: MouseButton::Left,
                                    position: point(target_x, origin.y),
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        });
                        if let Err(e) = r {
                            outcome = Err(e.to_string());
                            break;
                        }
                        phase = 10;
                    }
                    // Now drag `Sessions` (located above) before `Explorer`.
                    11 => {
                        let r = app.update_window(handle.into(), |_, window, cx| {
                            window.dispatch_event(
                                MouseDownEvent {
                                    button: MouseButton::Left,
                                    position: point(sessions_x, origin.y),
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        });
                        if let Err(e) = r {
                            outcome = Err(e.to_string());
                            break;
                        }
                        phase = 12;
                    }
                    12 => {
                        let r = app.update_window(handle.into(), |_, window, cx| {
                            window.dispatch_event(
                                MouseMoveEvent {
                                    position: point(sessions_x + px(18.0), origin.y),
                                    pressed_button: Some(MouseButton::Left),
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        });
                        if let Err(e) = r {
                            outcome = Err(e.to_string());
                            break;
                        }
                        phase = 13;
                    }
                    13 => {
                        let r = app.update_window(handle.into(), |_, window, cx| {
                            window.dispatch_event(
                                MouseMoveEvent {
                                    position: point(target_x, origin.y),
                                    pressed_button: Some(MouseButton::Left),
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        });
                        if let Err(e) = r {
                            outcome = Err(e.to_string());
                            break;
                        }
                        phase = 14;
                    }
                    15 => {
                        let r = app.update_window(handle.into(), |_, window, cx| {
                            window.dispatch_event(
                                MouseUpEvent {
                                    button: MouseButton::Left,
                                    position: point(target_x, origin.y),
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        });
                        if let Err(e) = r {
                            outcome = Err(e.to_string());
                            break;
                        }
                        phase = 16;
                    }
                    _ => {
                        let r = handle.update(app, |wb, _window, cx| -> Result<bool, String> {
                            match phase {
                                0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                                    let map = wb.pane_settings_bounds.borrow();
                                    let a = map
                                        .get(&(DockZone::Left, 0))
                                        .copied()
                                        .ok_or("missing pane bounds")?;
                                    origin = point(a.origin.x - px(215.0), a.origin.y + px(11.5));
                                    probe_x = origin.x + px(30.0);
                                    phase = 1;
                                }
                                4 => {
                                    let before = cx
                                        .default_global::<DockTabDropTarget>()
                                        .before;
                                    if before.is_none() {
                                        // First `None` while sweeping right is
                                        // the right half of the last tab
                                        // (`Sessions`), so its left half sits
                                        // 20px to the left.
                                        sessions_x = probe_x - px(20.0);
                                        phase = 5;
                                    } else if probe_x > origin.x + px(400.0) {
                                        return Err(format!(
                                            "probe ran past the tab row (last before={before:?})"
                                        ));
                                    } else {
                                        probe_x += px(10.0);
                                        phase = 3;
                                    }
                                }
                                6 => {
                                    let before = cx
                                        .default_global::<DockTabDropTarget>()
                                        .before;
                                    if before != Some(DockPanelView::Sessions) {
                                        return Err(format!(
                                            "expected Sessions under cursor, got {before:?}"
                                        ));
                                    }
                                    probe_x = origin.x;
                                    phase = 7;
                                }
                                8 => {
                                    let before = cx
                                        .default_global::<DockTabDropTarget>()
                                        .before;
                                    if before == Some(DockPanelView::Explorer) {
                                        target_x = probe_x;
                                        phase = 9;
                                    } else if probe_x < origin.x - px(200.0) {
                                        return Err(format!(
                                            "left probe ran past the tab row (last before={before:?})"
                                        ));
                                    } else {
                                        probe_x -= px(10.0);
                                        phase = 7;
                                    }
                                }
                                10 => {
                                    // The probe drop landed on `Explorer`
                                    // itself: `move_panel_tab` rejects
                                    // `before == view`, so nothing moved.
                                    if wb.dock_panes.left[0].open_tabs
                                        != vec![DockPanelView::Explorer, DockPanelView::Sessions]
                                    {
                                        return Err(format!(
                                            "probe drop was not a no-op: {:?}",
                                            wb.dock_panes.left[0].open_tabs
                                        ));
                                    }
                                    phase = 11;
                                }
                                14 => {
                                    let before = cx
                                        .default_global::<DockTabDropTarget>()
                                        .before;
                                    if before != Some(DockPanelView::Explorer) {
                                        return Err(format!(
                                            "expected Explorer as drop target, got {before:?}"
                                        ));
                                    }
                                    phase = 15;
                                }
                                16 => {
                                    if wb.dock_panes.left[0].open_tabs
                                        != vec![DockPanelView::Sessions, DockPanelView::Explorer]
                                    {
                                        return Err(format!(
                                            "drop did not land at the cursor position: {:?}",
                                            wb.dock_panes.left[0].open_tabs
                                        ));
                                    }
                                    if wb.dock_panes.left[0].active_tab
                                        != Some(DockPanelView::Sessions)
                                    {
                                        return Err("wrong active tab after move".into());
                                    }
                                    for t in &wb.tabs {
                                        t.primary_view.read(cx).session.shutdown();
                                    }
                                    for w in &wb.windows {
                                        if let Some(state) = &w.state {
                                            for t in &state.tabs {
                                                t.primary_view.read(cx).session.shutdown();
                                            }
                                        }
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
                }
            }
            if outcome.is_err() {
                outcome = Err(format!(
                    "phase {phase}, origin={origin:?}, probe_x={probe_x:?}, sessions_x={sessions_x:?}, target_x={target_x:?}: {}",
                    outcome.unwrap_err()
                ));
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
        .expect("same-pane panel drag GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and real PTYs"]
fn exit_and_close_confirmation_preserves_sessions_on_cancel_and_works_when_locked() {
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
            for _ in 0..120 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let r = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            wb.new_window(window, cx);
                            phase = 1;
                        }
                        1 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            wb.execute_top_menu_code(13, window, cx);
                            if !matches!(wb.window_dialog, Some(WindowDialog::Exit)) {
                                return Err("menu exit skipped confirmation".into());
                            }
                            wb.cancel_window_dialog(window, cx);
                            if wb.windows.len() != 2
                                || !wb.tabs[0].primary_view.read(cx).session.is_alive()
                                || !wb.windows[0].state.as_ref().unwrap().tabs[0]
                                    .primary_view
                                    .read(cx)
                                    .session
                                    .is_alive()
                            {
                                return Err("cancel exit lost sessions".into());
                            }
                            wb.execute_top_menu_code(11, window, cx);
                            if !matches!(wb.window_dialog, Some(WindowDialog::CloseTabs))
                                || wb.pending_close_tabs.len() != 1
                            {
                                return Err("close view skipped confirmation".into());
                            }
                            wb.cancel_window_dialog(window, cx);
                            wb.execute_top_menu_code(12, window, cx);
                            if !matches!(wb.window_dialog, Some(WindowDialog::CloseTabs)) {
                                return Err("close all skipped confirmation".into());
                            }
                            wb.cancel_window_dialog(window, cx);
                            wb.lock_settings.skip_prompt = true;
                            wb.request_lock(window, cx);
                            if wb.lock_view != Some(LockView::Locked) {
                                return Err("lock failed".into());
                            }
                            wb.request_exit(window, cx);
                            if !matches!(wb.window_dialog, Some(WindowDialog::Exit)) {
                                return Err("locked exit skipped confirmation".into());
                            }
                            phase = 2;
                        }
                        2 => {
                            wb.cancel_window_dialog(window, cx);
                            if wb.lock_view != Some(LockView::Locked)
                                || !wb.tabs[0].primary_view.read(cx).session.is_alive()
                            {
                                return Err("cancel unlocked or stopped session".into());
                            }
                            wb.request_exit(window, cx);
                            *output.lock().unwrap() = Some(Ok(()));
                            wb.submit_window_dialog(window, cx);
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
            if let Err(error) = outcome {
                *output.lock().unwrap() = Some(Err(format!("phase {phase}: {error}")));
                app.update(|app| app.quit());
            }
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("exit confirmation GUI regression");
}

#[test]
#[ignore = "requires isolated X11 and real PTYs; followed by restore test"]
fn save_multi_workspace_state() {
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
            for _ in 0..150 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let r = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            if wb
                                .explorer
                                .folders
                                .iter()
                                .map(|f| f.id.as_str())
                                .collect::<Vec<_>>()
                                != ["folder-shell", "folder-local"]
                            {
                                return Err("fresh explorer contains unexpected folders".into());
                            }
                            #[cfg(not(windows))]
                            if wb
                                .explorer
                                .profiles
                                .iter()
                                .map(|p| p.name.as_str())
                                .collect::<Vec<_>>()
                                != metroterm_session::ExplorerTree::default()
                                    .profiles
                                    .iter()
                                    .map(|p| p.name.as_str())
                                    .collect::<Vec<_>>()
                            {
                                return Err("fresh explorer has unexpected shell presets".into());
                            }
                            wb.explorer.folders.push(metroterm_session::SessionFolder {
                                id: "user-test-folder".into(),
                                name: "User folder".into(),
                                parent_id: None,
                                collapsed: false,
                            });
                            let mut user_profile = ConnectionProfile::local_default();
                            user_profile.id = "user-test-profile".into();
                            user_profile.name = "User profile".into();
                            user_profile.folder_id = Some("user-test-folder".into());
                            wb.explorer.profiles.push(user_profile);
                            let path = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                                .join("private-filer-a");
                            std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
                            wb.filer.follow_terminal = false;
                            wb.filer.navigate_to(&path);
                            wb.filer_path_draft = wb.filer.current_dir.display().to_string();
                            wb.tabs[0].title = "MOVED_PERSIST".into();
                            if !wb.dock_panes.split_pane(DockZone::Left, 0)
                                || !wb.dock_panes.move_panel_tab(
                                    (DockZone::Left, 0),
                                    DockPanelView::Explorer,
                                    (DockZone::Left, 1),
                                    None,
                                )
                            {
                                return Err("cannot configure pane layout".into());
                            }
                            wb.new_window(window, cx);
                            phase = 1;
                        }
                        1 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            let path = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                                .join("private-filer-b");
                            std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
                            wb.filer.follow_terminal = false;
                            wb.filer.navigate_to(&path);
                            wb.filer_path_draft = wb.filer.current_dir.display().to_string();
                            wb.switch_window(0, window, cx);
                            if !wb.filer.current_dir.ends_with("private-filer-a") {
                                return Err(
                                    "in-memory workspace filer path was not preserved".into()
                                );
                            }
                            let drag = TerminalTabDrag {
                                id: wb.tabs[0].id.clone(),
                                workspace: 0,
                                label: "MOVED_PERSIST".into(),
                                icon: IconName::Terminal,
                                ui: wb.theme.ui,
                                cursor_offset: point(px(0.0), px(0.0)),
                            };
                            wb.move_tab_to_workspace(&drag, 1, window, cx);
                            if !wb.tabs.is_empty() {
                                return Err("tab transfer failed".into());
                            }
                            wb.switch_window(1, window, cx);
                            if !wb.filer.current_dir.ends_with("private-filer-b") {
                                return Err(
                                    "second workspace filer path was not preserved in memory"
                                        .into(),
                                );
                            }
                            wb.persist_workspaces();
                            let saved =
                                std::fs::read_to_string(Workbench::persistence_path().unwrap())
                                    .map_err(|e| e.to_string())?;
                            if saved.contains("filer_path") || saved.contains("private-filer-") {
                                return Err("filer path leaked to persisted configuration".into());
                            }
                            if !Workbench::persistence_path().is_some_and(|p| p.exists()) {
                                return Err("layout not saved".into());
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
        .expect("save workspaces");
}

#[test]
#[ignore = "requires isolated X11 and real PTYs; follows save_multi_workspace_state in another process"]
fn restore_multi_workspace_state_in_new_process() {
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
            for _ in 0..150 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let r = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 => {
                            if !wb.explorer.folders.iter().any(|f| f.id == "user-test-folder" && f.name == "User folder")
                                || !wb.explorer.profiles.iter().any(|p| p.id == "user-test-profile" && p.folder_id.as_deref() == Some("user-test-folder")) {
                                return Err("existing user explorer data was not restored".into());
                            }
                            let start_dir = std::env::current_dir().map_err(|e| e.to_string())?;
                            if wb.filer.current_dir != start_dir || wb.filer.follow_terminal {
                                return Err(format!("active filer restored an old path or lost follow setting: {:?}", wb.filer.current_dir));
                            }
                            if wb.windows.first().and_then(|w| w.state.as_ref()).is_none_or(|s| s.filer.current_dir != start_dir || s.filer.follow_terminal) {
                                return Err("inactive filer restored an old path or lost follow setting".into());
                            }
                            if wb.windows.len() != 2 || wb.current_window != 1 || wb.tabs.len() != 2
                            {
                                return Err(format!(
                                    "wrong restored counts: {}, {}, {}",
                                    wb.windows.len(),
                                    wb.current_window,
                                    wb.tabs.len()
                                ));
                            }
                            if wb.tabs[wb.active_tab_idx].title != "MOVED_PERSIST" {
                                return Err("active tab not restored".into());
                            }
                            let src = wb.windows[0].state.as_ref().ok_or("missing source")?;
                            if !src.tabs.is_empty()
                                || src.dock_panes.left.len() != 3
                                || src.dock_panes.find_view(DockPanelView::Explorer)
                                    != Some((DockZone::Left, 1))
                            {
                                return Err(
                                    "source layout or moved tab restored incorrectly".into()
                                );
                            }
                            if !wb
                                .terminal_split
                                .as_ref()
                                .and_then(|t| t.group(&wb.tabs[wb.active_tab_idx].id))
                                .is_some_and(|g| g.len() == 2)
                            {
                                return Err("destination group not restored".into());
                            }
                            if wb
                                .tabs
                                .iter()
                                .all(|t| t.primary_view.read(cx).session.is_alive())
                            {
                                wb.tabs[wb.active_tab_idx]
                                    .primary_view
                                    .read(cx)
                                    .session
                                    .send_raw(b"printf 'RESTORED_%s\\n' WORKSPACE\n".to_vec());
                                phase = 1;
                            }
                        }
                        1 if wb.tabs[wb.active_tab_idx]
                            .primary_view
                            .read(cx)
                            .snapshot
                            .rows
                            .iter()
                            .any(|r| r.text.contains("RESTORED_WORKSPACE")) =>
                        {
                            wb.switch_window(0, window, cx);
                            if !wb.tabs.is_empty() {
                                return Err("source not empty after switch".into());
                            }
                            for w in &wb.windows {
                                if let Some(s) = &w.state {
                                    for t in &s.tabs {
                                        t.primary_view.read(cx).session.shutdown();
                                    }
                                }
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
        .expect("restore workspaces");
}

#[test]
#[ignore = "requires isolated X11 and real PTYs"]
fn workspace_transfer_blocks_sender_and_preserves_source_successor() {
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
            for _ in 0..150 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let r = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            let profile = wb.tabs[0].profile.clone();
                            wb.spawn_tab_from_profile(profile, cx);
                            phase = 1;
                        }
                        1 if wb.tabs.len() == 2
                            && wb.tabs[1].primary_view.read(cx).session.is_alive() =>
                        {
                            wb.new_window(window, cx);
                            phase = 2;
                        }
                        2 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            wb.switch_window(0, window, cx);
                            let active = wb.tabs[1].id.clone();
                            let successor = wb.tabs[0].id.clone();
                            let entity = wb.tabs[1].primary_view.entity_id();
                            let drag = TerminalTabDrag {
                                id: active.clone(),
                                workspace: 0,
                                label: "PTY".into(),
                                icon: IconName::Terminal,
                                ui: wb.theme.ui,
                                cursor_offset: point(px(0.0), px(0.0)),
                            };
                            wb.sender.selected_tab_ids.push(active.clone());
                            wb.sender.is_running = true;
                            wb.move_tab_to_workspace(&drag, 1, window, cx);
                            if wb.tabs.len() != 2 {
                                return Err("source Sender did not block transfer".into());
                            }
                            wb.sender.is_running = false;
                            {
                                let state = wb.windows[1].state.as_mut().unwrap();
                                state.sender.is_running = true;
                            }
                            wb.move_tab_to_workspace(&drag, 1, window, cx);
                            if wb.tabs.len() != 2 {
                                return Err("destination Sender did not block transfer".into());
                            }
                            {
                                let state = wb.windows[1].state.as_mut().unwrap();
                                state.sender.is_running = false;
                                state.layout.theme_mode = MetroThemeMode::Light;
                                state.layout.font_size_px = 20.0;
                            }
                            wb.move_tab_to_workspace(&drag, 1, window, cx);
                            if wb.tabs.len() != 1
                                || wb.tabs[wb.active_tab_idx].id != successor
                                || wb.sender.selected_tab_ids.contains(&active)
                            {
                                return Err("source successor or Sender selection incorrect".into());
                            }
                            let dest = wb.windows[1].state.as_ref().unwrap();
                            let moved = dest
                                .tabs
                                .iter()
                                .find(|t| t.id == active)
                                .ok_or("target missing tab")?;
                            let view = moved.primary_view.read(cx);
                            if moved.primary_view.entity_id() != entity
                                || !view.session.is_alive()
                                || view.theme.mode != MetroThemeMode::Light
                                || view.font_size_px != 20.0
                            {
                                return Err(
                                    "moved entity or destination appearance incorrect".into()
                                );
                            }
                            for t in &wb.tabs {
                                t.primary_view.read(cx).session.shutdown();
                            }
                            for t in &dest.tabs {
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
        .expect("workspace transfer guards");
}

#[test]
#[ignore = "requires isolated X11 and real local PTYs"]
fn closing_background_workspace_requires_confirmation_and_keeps_current_session() {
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
            let mut old_session = None;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..150 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let r = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            old_session = Some(wb.tabs[0].primary_view.read(cx).session.clone());
                            wb.new_window(window, cx);
                            phase = 1;
                        }
                        1 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            wb.ask_window_dialog(WindowDialog::Close(0), window, cx);
                            wb.cancel_window_dialog(window, cx);
                            if wb.windows.len() != 2 || !old_session.as_ref().unwrap().is_alive() {
                                return Err("cancel closed background workspace".into());
                            }
                            wb.ask_window_dialog(WindowDialog::Close(0), window, cx);
                            wb.submit_window_dialog(window, cx);
                            if wb.windows.len() != 1
                                || wb.current_window != 0
                                || !wb.tabs[0].primary_view.read(cx).session.is_alive()
                            {
                                return Err(
                                    "closing background workspace damaged active workspace".into(),
                                );
                            }
                            phase = 2;
                        }
                        2 if !old_session.as_ref().unwrap().is_alive() => {
                            wb.tabs[0].primary_view.read(cx).session.shutdown();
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
        .expect("background workspace close");
}

#[test]
#[ignore = "requires isolated X11 and real PTYs"]
fn native_close_confirmations_cancel_and_confirm() {
    use crate::shell::dialogs::confirm::NativeCloseConfirmation;
    use gpui::Keystroke;
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let main = app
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
            let mut old_tab = String::new();
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..180 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if matches!(phase, 1 | 3 | 5 | 7) {
                    let confirmation = app.update(|cx| {
                        cx.windows()
                            .into_iter()
                            .find_map(|h| h.downcast::<NativeCloseConfirmation>())
                    });
                    if let Some(confirmation) = confirmation {
                        let key = if phase == 3 || phase == 5 {
                            "enter"
                        } else {
                            "escape"
                        };
                        app.update_window(confirmation.into(), |_, window, cx| {
                            window.dispatch_event(
                                KeyDownEvent {
                                    keystroke: Keystroke::parse(key).unwrap(),
                                    is_held: false,
                                    prefer_character_input: false,
                                }
                                .to_platform_input(),
                                cx,
                            );
                        })
                        .unwrap();
                        phase += 1;
                    }
                    continue;
                }
                let step = main.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            old_tab = wb.tabs[0].id.clone();
                            wb.request_close_tabs(vec![old_tab.clone()], window, cx);
                            phase = 1;
                        }
                        2 if wb.window_dialog.is_none() => {
                            if !wb.tabs.iter().any(|t| {
                                t.id == old_tab && t.primary_view.read(cx).session.is_alive()
                            }) {
                                return Err("cancel killed the tab".into());
                            }
                            wb.request_close_tabs(vec![old_tab.clone()], window, cx);
                            phase = 3;
                        }
                        4 if wb.window_dialog.is_none() => {
                            if wb.tabs.iter().any(|t| t.id == old_tab) {
                                return Err("confirmed tab still present".into());
                            }
                            wb.new_window(window, cx);
                            wb.ask_window_dialog(WindowDialog::Close(0), window, cx);
                            phase = 5;
                        }
                        6 if wb.window_dialog.is_none() => {
                            if wb.windows.len() != 1 {
                                return Err("workspace did not close".into());
                            }
                            wb.lock_settings.skip_prompt = true;
                            wb.request_lock(window, cx);
                            wb.request_exit(window, cx);
                            phase = 7;
                        }
                        8 if wb.window_dialog.is_none() => {
                            if wb.lock_view != Some(LockView::Locked) {
                                return Err("cancel exit unlocked app".into());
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
                match step {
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
        .unwrap()
        .expect("native confirmation regression");
}
