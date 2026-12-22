//! Linux GUI and real-process regressions for monitor safety.
use super::*;
use std::sync::{Arc, Mutex};

#[test]
#[ignore = "requires isolated X11 and Linux pidfd support"]
fn monitor_signals_require_confirmation_and_reject_stale_identity() {
    let child = std::process::Command::new("/bin/sleep")
        .arg("30")
        .spawn()
        .expect("spawn test process");
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let mut child = child;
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
                        0 => {
                            let before = wb.monitor_local_history_len(cx);
                            wb.monitor_sample(cx);
                            if wb.monitor_local_history_len(cx) != before {
                                return Err("hidden monitor sampled".into());
                            }
                            wb.select_dock_view(DockZone::Right, 0, DockPanelView::Monitor, cx);
                            let before = wb.monitor_local_history_len(cx);
                            wb.monitor_set_paused(cx, true);
                            wb.monitor_sample(cx);
                            if wb.monitor_local_history_len(cx) != before {
                                return Err("paused monitor sampled".into());
                            }
                            wb.monitor_set_paused(cx, false);
                            wb.monitor_sample(cx);
                            let processes = wb.monitor_local_processes(cx);
                            if let Some(p) = processes.iter().find(|p| p.pid == child.id()) {
                                let target = MonitorProcessTarget {
                                    tab_id: wb.tabs[wb.active_tab_idx].id.clone(),
                                    workspace: wb.current_window,
                                    remote_lease: None,
                                    safe_actions: true,
                                    pid: p.pid,
                                    start_ticks: p.start_ticks,
                                    name: p.name.clone(),
                                };
                                wb.monitor_set_process_target(
                                    cx,
                                    Some(MonitorProcessTarget {
                                        safe_actions: false,
                                        ..target.clone()
                                    }),
                                );
                                wb.monitor_process_action(MonitorProcessAction::Kill, window, cx);
                                if wb.dialog_state.window_dialog.is_some()
                                    || child.try_wait().map_err(|e| e.to_string())?.is_some()
                                {
                                    return Err(
                                        "unsafe platform process action was not blocked".into()
                                    );
                                }
                                wb.monitor_set_process_target(cx, Some(target.clone()));
                                wb.monitor_process_action(
                                    MonitorProcessAction::Terminate,
                                    window,
                                    cx,
                                );
                                if !matches!(
                                    wb.dialog_state.window_dialog,
                                    Some(WindowDialog::SignalProcess)
                                ) {
                                    return Err("terminate skipped confirmation".into());
                                }
                                wb.cancel_window_dialog(window, cx);
                                if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                                    return Err("cancel signalled process".into());
                                }
                                wb.monitor_set_process_target(
                                    cx,
                                    Some(MonitorProcessTarget {
                                        start_ticks: target.start_ticks.wrapping_add(1),
                                        ..target.clone()
                                    }),
                                );
                                wb.monitor_process_action(MonitorProcessAction::Kill, window, cx);
                                wb.submit_window_dialog(window, cx);
                                if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                                    return Err("stale identity signalled process".into());
                                }
                                wb.monitor_set_process_target(cx, Some(target.clone()));
                                wb.monitor_process_action(MonitorProcessAction::Kill, window, cx);
                                let transport = wb.tabs[wb.active_tab_idx].profile.transport;
                                wb.tabs[wb.active_tab_idx].profile.transport =
                                    term_core::TransportKind::Ssh;
                                wb.submit_window_dialog(window, cx);
                                if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                                    return Err("remote session signalled local PID".into());
                                }
                                let before = wb.monitor_local_history_len(cx);
                                wb.monitor_sample(cx);
                                if wb.monitor_local_history_len(cx) != before {
                                    return Err("remote session sampled local host".into());
                                }
                                wb.tabs[wb.active_tab_idx].profile.transport = transport;
                                wb.monitor_set_process_target(cx, Some(target));
                                wb.monitor_process_action(MonitorProcessAction::Kill, window, cx);
                                wb.submit_window_dialog(window, cx);
                                phase = 1;
                            }
                        }
                        1 if child.try_wait().map_err(|e| e.to_string())?.is_some() => {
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
            let _ = child.kill();
            let _ = child.wait();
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
        .expect("monitor process confirmation");
}

#[test]
#[ignore = "requires isolated X11 and disposable SSH server"]
fn remote_monitor_isolated_across_pause_switch_disconnect_and_reconnect() {
    let port = std::env::var("METROTERM_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
    run_gui_phases(
        300,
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
            let mut ticks = 0;
            let mut old_history = 0;

            update_workbench(handle, app, |wb, window, cx| -> Result<bool, String> {
                match *phase {
                    0 => {
                        let mut p = ConnectionProfile::local_default();
                        p.transport = TransportKind::Ssh;
                        p.host = "127.0.0.1".into();
                        p.port = port;
                        p.username = username.clone();
                        wb.spawn_tab_from_profile(p, cx);
                        wb.select_dock_view(DockZone::Right, 0, DockPanelView::Monitor, cx);
                        *phase = 1;
                    }
                    1 if wb.ssh_prompt.is_some() => {
                        wb.respond_ssh_prompt(true, window, cx);
                        *phase = 2;
                    }
                    2 if wb.monitor_remote_ready(cx) => {
                        let sample = wb.monitor_remote_latest(cx);
                        if sample.mem_total_bytes == 0
                            || sample.process_count == 0
                            || !sample
                                .top_processes
                                .iter()
                                .any(|p| p.pid == std::process::id())
                        {
                            return Err("invalid real SSH sample".into());
                        }
                        if !wb.monitor_local_history_empty(cx) {
                            return Err("local sampling ran for SSH".into());
                        }
                        wb.monitor_set_paused(cx, true);
                        wb.poll_monitor(cx);
                        old_history = wb.monitor_remote_history_len(cx);
                        ticks = 0;
                        *phase = 3;
                    }
                    3 => {
                        ticks += 1;
                        if ticks >= 25 {
                            if wb.monitor_remote_history_len(cx) != old_history {
                                return Err("paused SSH monitor sampled".into());
                            }
                            wb.monitor_set_paused(cx, false);
                            wb.set_zone_visible(DockZone::Right, false);
                            wb.poll_monitor(cx);
                            ticks = 0;
                            *phase = 7;
                        }
                    }
                    7 => {
                        ticks += 1;
                        if ticks >= 25 {
                            if wb.monitor_remote_history_len(cx) != old_history {
                                return Err("hidden SSH monitor sampled".into());
                            }
                            wb.activate_terminal_tab(0, cx);
                            wb.poll_monitor(cx);
                            if wb.monitor_remote_tab_active(cx) {
                                return Err("remote sample survived switch".into());
                            }
                            wb.activate_terminal_tab(1, cx);
                            wb.set_zone_visible(DockZone::Right, true);
                            wb.poll_monitor(cx);
                            *phase = 4;
                        }
                    }
                    4 if wb.monitor_remote_ready(cx) => {
                        wb.tabs[1].primary_view.read(cx).session.disconnect();
                        *phase = 5;
                    }
                    5 if !wb.tabs[1].primary_view.read(cx).session.is_alive() => {
                        wb.poll_monitor(cx);
                        if wb.monitor_is_current_remote(cx) {
                            return Err("disconnected SSH sample still active".into());
                        }
                        wb.tabs[1].primary_view.read(cx).session.reconnect();
                        *phase = 6;
                    }
                    6 if wb.monitor_remote_ready(cx) => {
                        // Request a fresh sample and immediately minimize: any in-flight result
                        // must be discarded once the visibility event is processed.
                        wb.monitor_set_remote_next_now(cx);
                        wb.poll_monitor(cx);
                        window.minimize_window();
                        *phase = 8;
                    }
                    8 if !wb.monitor_window_visible(cx) => {
                        old_history = wb.monitor_remote_history_len(cx);
                        ticks = 0;
                        *phase = 9;
                    }
                    9 => {
                        ticks += 1;
                        if ticks >= 25 {
                            if wb.monitor_remote_history_len(cx) != old_history {
                                return Err("minimized SSH monitor sampled".into());
                            }
                            window.activate_window();
                            *phase = 10;
                        }
                    }
                    10 if wb.monitor_window_visible(cx)
                        && wb.monitor_remote_history_len(cx) > old_history =>
                    {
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
    .expect("real SSH monitor GUI");
}

#[test]
#[ignore = "requires isolated X11, disposable SSH and remote Python pidfd"]
fn remote_process_signal_confirmation_and_stale_identity() {
    let port = std::env::var("METROTERM_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
    let child = std::process::Command::new("/bin/sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let mut child = child;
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
            let mut saved = None;
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..200 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let r = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 => {
                            let mut p = ConnectionProfile::local_default();
                            p.transport = TransportKind::Ssh;
                            p.host = "127.0.0.1".into();
                            p.port = port;
                            p.username = username.clone();
                            wb.spawn_tab_from_profile(p, cx);
                            wb.select_dock_view(DockZone::Right, 0, DockPanelView::Monitor, cx);
                            phase = 1;
                        }
                        1 if wb.ssh_prompt.is_some() => {
                            wb.respond_ssh_prompt(true, window, cx);
                            phase = 2;
                        }
                        2 if wb.monitor_is_current_remote(cx) => {
                            let processes = wb.monitor_remote_processes(cx);
                            if let Some(p) = processes.iter().find(|p| p.pid == child.id()) {
                                let target = MonitorProcessTarget {
                                    tab_id: wb.tabs[wb.active_tab_idx].id.clone(),
                                    workspace: wb.current_window,
                                    remote_lease: wb.monitor_remote_lease(cx),
                                    safe_actions: true,
                                    pid: p.pid,
                                    start_ticks: p.start_ticks,
                                    name: p.name.clone(),
                                };
                                wb.monitor_set_process_target(cx, Some(target.clone()));
                                wb.monitor_process_action(MonitorProcessAction::Kill, window, cx);
                                if !matches!(
                                    wb.dialog_state.window_dialog,
                                    Some(WindowDialog::SignalProcess)
                                ) {
                                    return Err("remote signal skipped confirmation".into());
                                }
                                wb.cancel_window_dialog(window, cx);
                                if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                                    return Err("cancel killed child".into());
                                }
                                wb.monitor_set_process_target(
                                    cx,
                                    Some(MonitorProcessTarget {
                                        start_ticks: target.start_ticks + 1,
                                        ..target.clone()
                                    }),
                                );
                                wb.monitor_process_action(MonitorProcessAction::Kill, window, cx);
                                wb.submit_window_dialog(window, cx);
                                saved = Some(target);
                                phase = 3;
                            }
                        }
                        3 if !wb.monitor_remote_action_running(cx) => {
                            if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                                return Err("stale remote identity killed child".into());
                            }
                            if !wb.status_message.contains("failed") {
                                return Err(format!(
                                    "stale action did not report failure: {}",
                                    wb.status_message
                                ));
                            }
                            let target = saved.take();
                            wb.monitor_set_process_target(cx, target);
                            wb.monitor_process_action(MonitorProcessAction::Kill, window, cx);
                            wb.submit_window_dialog(window, cx);
                            phase = 4;
                        }
                        4 if child.try_wait().map_err(|e| e.to_string())?.is_some() => {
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
            let _ = child.kill();
            let _ = child.wait();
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
        .expect("remote process confirmation");
}

#[test]
#[ignore = "requires X11 window manager with minimize and restore"]
fn minimized_window_stops_monitor_sampling_and_restores_it() {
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
            let mut ticks = 0;
            let mut history = 0;

            update_workbench(handle, app, |wb, window, cx| -> Result<bool, String> {
                match *phase {
                    0 if wb.monitor_window_visible(cx) => {
                        wb.select_dock_view(DockZone::Right, 0, DockPanelView::Monitor, cx);
                        window.minimize_window();
                        *phase = 1;
                    }
                    1 if !wb.monitor_window_visible(cx) => {
                        history = wb.monitor_local_history_len(cx);
                        ticks = 0;
                        *phase = 2;
                    }
                    2 => {
                        ticks += 1;
                        if ticks >= 25 {
                            if wb.monitor_local_history_len(cx) != history {
                                return Err("monitor sampled while window minimized".into());
                            }
                            window.activate_window();
                            *phase = 3;
                        }
                    }
                    3 if wb.monitor_window_visible(cx)
                        && wb.monitor_local_history_len(cx) > history =>
                    {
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
    .expect("monitor window visibility");
}
