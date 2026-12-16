//! X11 integration test: inject lifecycle actions while real SSH prompts are displayed.
use super::*;
use std::sync::{Arc, Mutex};

#[test]
#[ignore = "requires X11 and the disposable controlled SSH fixture"]
fn ssh_pending_prompts_are_cleared_on_lock_and_tab_close() {
    let port: u16 = std::env::var("METROTERM_GUI_TEST_SSH_PORT")
        .expect("fixture port")
        .parse()
        .expect("numeric fixture port");
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let result_task = result.clone();
    crate::desktop_application().run(move |app| {
        crate::actions::register_keybindings(app);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(30.0), px(30.0)),
                size(px(1100.0), px(720.0)),
            ))),
            show: true,
            ..Default::default()
        };
        let handle = app
            .open_window(options, |_, cx| {
                cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx))
            })
            .expect("open X11 workbench");
        app.spawn(async move |app| {
            let mut profile = ConnectionProfile::local_default();
            profile.id = "ssh-lock-fixture".into();
            profile.name = "SSH lock fixture".into();
            profile.transport = TransportKind::Ssh;
            profile.host = "127.0.0.1".into();
            profile.port = port;
            profile.username = "mfa".into();
            profile.shell = None;
            profile.initial_cwd = None;
            let mut phase = 0;
            let mut fallback_probed = false;
            let mut cancelled_session: Option<TerminalSessionHandle> = None;
            let mut outcome = Err("timed out waiting for SSH GUI phases".to_owned());
            for _ in 0..200 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let step = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 if !fallback_probed => {
                            // Exercise the in-window filer menu after its extraction.
                            wb.active_popover = Some(FloatingPopover::FilerMore);
                            wb.native_workbench_popup_open = false;
                            fallback_probed = true;
                            cx.notify();
                        }
                        0 => {
                            wb.close_popovers();
                            wb.spawn_tab_from_profile(profile.clone(), cx);
                            phase = 1;
                        }
                        1 if wb.ssh_prompt.is_some() => {
                            let session = wb.ssh_prompt.as_ref().unwrap().1.clone();
                            wb.request_lock(window, cx);
                            if wb.ssh_prompt.is_some() || wb.lock_view.is_none() {
                                return Err("host prompt survived lock".into());
                            }
                            cancelled_session = Some(session);
                            phase = 2;
                        }
                        2 if cancelled_session.as_ref().is_some_and(|s| {
                            s.runtime_state() == SessionRuntimeState::Disconnected
                        }) =>
                        {
                            let home = dirs::home_dir().ok_or("missing HOME")?;
                            if home.join(".metrotermGpu/ssh/known_hosts").exists() {
                                return Err("locking approved an untrusted host".into());
                            }
                            wb.lock_view = None;
                            wb.active_input = ActiveTextInput::None;
                            wb.spawn_tab_from_profile(profile.clone(), cx);
                            phase = 3;
                        }
                        3 if wb.ssh_prompt.is_some() => {
                            wb.respond_ssh_prompt(true, window, cx);
                            phase = 4;
                        }
                        4 if wb.ssh_password_prompt.is_some() => {
                            let session = wb.ssh_password_prompt.as_ref().unwrap().1.clone();
                            wb.ssh_password =
                                Zeroizing::new("fixture-password-never-submit".into());
                            wb.ssh_remember_password = true;
                            wb.request_lock(window, cx);
                            if wb.lock_view.is_none()
                                || wb.ssh_password_prompt.is_some()
                                || !wb.ssh_password.is_empty()
                                || wb.ssh_remember_password
                            {
                                return Err("password state survived lock".into());
                            }
                            cancelled_session = Some(session);
                            phase = 5;
                        }
                        5 if cancelled_session.as_ref().is_some_and(|s| {
                            s.runtime_state() == SessionRuntimeState::Disconnected
                        }) =>
                        {
                            wb.lock_view = None;
                            wb.active_input = ActiveTextInput::None;
                            wb.spawn_tab_from_profile(profile.clone(), cx);
                            phase = 6;
                        }
                        6 if wb.ssh_password_prompt.is_some() => {
                            let session = wb.ssh_password_prompt.as_ref().unwrap().1.clone();
                            wb.ssh_password =
                                Zeroizing::new("fixture-tab-secret-never-submit".into());
                            wb.ssh_remember_password = true;
                            let idx = wb
                                .tabs
                                .iter()
                                .position(|tab| {
                                    tab.primary_view.read(cx).session.session_id
                                        == session.session_id
                                })
                                .ok_or("SSH prompt tab missing")?;
                            wb.close_tab(idx, cx);
                            if wb.ssh_password_prompt.is_some()
                                || !wb.ssh_password.is_empty()
                                || wb.ssh_remember_password
                            {
                                return Err("password state survived tab close".into());
                            }
                            cancelled_session = Some(session);
                            phase = 7;
                        }
                        7 if cancelled_session.as_ref().is_some_and(|s| {
                            s.runtime_state() == SessionRuntimeState::Disconnected
                        }) =>
                        {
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
                    Ok(Err(error)) => {
                        outcome = Err(error);
                        break;
                    }
                    Err(error) => {
                        outcome = Err(format!("window update failed: {error}"));
                        break;
                    }
                }
            }
            *result_task.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI task exited without a result")
        .expect("SSH GUI lifecycle test failed");
}

#[test]
#[ignore = "requires X11 and the disposable controlled SSH fixture"]
fn ssh_tabs_share_connection_and_close_independently() {
    let port: u16 = std::env::var("METROTERM_GUI_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let result_task = result.clone();
    crate::desktop_application().run(move |app| {
        crate::actions::register_keybindings(app);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(30.0), px(30.0)),
                size(px(1100.0), px(720.0)),
            ))),
            show: true,
            ..Default::default()
        };
        let handle = app
            .open_window(options, |_, cx| {
                cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx))
            })
            .unwrap();
        app.spawn(async move |app| {
            let mut profile = ConnectionProfile::local_default();
            profile.id = "gui-ssh-shared".into();
            profile.name = "Shared SSH fixture".into();
            profile.transport = TransportKind::Ssh;
            profile.host = "127.0.0.1".into();
            profile.port = port;
            profile.username = "test".into();
            profile.ssh_auth = SshAuthPreference::Password;
            profile.shell = None;
            profile.initial_cwd = None;
            let mut phase = 0;
            let mut first: Option<TerminalSessionHandle> = None;
            let mut second: Option<TerminalSessionHandle> = None;
            let mut stable_ticks = 0;
            let mut outcome = Err("timed out waiting for shared SSH GUI phases".to_owned());
            for _ in 0..200 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let step = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 => {
                            wb.spawn_tab_from_profile(profile.clone(), cx);
                            first = wb
                                .tabs
                                .last()
                                .map(|tab| tab.primary_view.read(cx).session.clone());
                            phase = 1;
                        }
                        1 if wb.ssh_prompt.is_some() => {
                            wb.respond_ssh_prompt(true, window, cx);
                            phase = 2;
                        }
                        2 if wb.ssh_password_prompt.is_some() => {
                            wb.ssh_password = Zeroizing::new("fixture-password".into());
                            wb.respond_ssh_password(true, window, cx);
                            phase = 3;
                        }
                        3 if first.as_ref().is_some_and(|s| s.is_alive()) => {
                            wb.spawn_tab_from_profile(profile.clone(), cx);
                            second = wb
                                .tabs
                                .last()
                                .map(|tab| tab.primary_view.read(cx).session.clone());
                            phase = 4;
                        }
                        4 if second.as_ref().is_some_and(|s| s.is_alive()) => {
                            if wb.ssh_prompt.is_some() || wb.ssh_password_prompt.is_some() {
                                return Err("second tab requested authentication".into());
                            }
                            let first = first.as_ref().ok_or("first tab missing")?;
                            let idx = wb
                                .tabs
                                .iter()
                                .position(|tab| {
                                    tab.primary_view.read(cx).session.session_id == first.session_id
                                })
                                .ok_or("first tab not found")?;
                            wb.close_tab(idx, cx);
                            phase = 5;
                        }
                        5 => {
                            if !second.as_ref().is_some_and(|s| s.is_alive()) {
                                return Err("closing first tab disconnected second".into());
                            }
                            stable_ticks += 1;
                            if stable_ticks >= 5 {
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
                        outcome = Err(format!("window update failed: {error}"));
                        break;
                    }
                }
            }
            *result_task.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI task did not finish")
        .expect("shared SSH GUI test failed");
}
