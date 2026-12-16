//! Isolated X11 test for creating a proxied TCP profile.
use super::*;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

#[test]
#[ignore = "requires isolated X11"]
fn proxy_profile_creates_live_session_and_exchanges_bytes() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || -> Result<(), String> {
        let (mut socket, _) = listener.accept().map_err(|e| e.to_string())?;
        socket
            .set_read_timeout(Some(Duration::from_secs(15)))
            .map_err(|e| e.to_string())?;
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            socket.read_exact(&mut byte).map_err(|e| e.to_string())?;
            request.push(byte[0]);
        }
        if !request.starts_with(b"CONNECT target.invalid:3333 HTTP/1.1\r\n") {
            return Err("proxy target mismatch".into());
        }
        socket
            .write_all(b"HTTP/1.1 200 OK\r\n\r\nPROXY_READY\r\n")
            .map_err(|e| e.to_string())?;
        let mut bytes = [0; 6];
        socket.read_exact(&mut bytes).map_err(|e| e.to_string())?;
        if &bytes != b"GUI_GO" {
            return Err(format!("unexpected input {bytes:?}"));
        }
        socket
            .write_all(b"PROXY_REPLY\r\n")
            .map_err(|e| e.to_string())?;
        std::thread::sleep(Duration::from_millis(500));
        Ok(())
    });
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
            let mut phase = 0;
            let mut session: Option<TerminalSessionHandle> = None;
            let mut outcome = Err("timed out waiting for Proxy GUI session".to_owned());
            for _ in 0..150 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    match phase {
                        0 => {
                            wb.draft_session_name = "Proxy fixture".into();
                            wb.draft_session_host = "target.invalid".into();
                            wb.draft_session_port = 3333;
                            wb.draft_transport = TransportKind::RawTcp;
                            wb.draft_proxy_kind = ProxyKind::HttpConnect;
                            wb.draft_proxy_host = "127.0.0.1".into();
                            wb.draft_proxy_port = port;
                            wb.draft_local_echo = true;
                            wb.submit_new_session_draft(cx);
                            let profile = wb
                                .explorer
                                .profiles
                                .iter()
                                .find(|p| p.name == "Proxy fixture")
                                .ok_or("profile not saved")?;
                            if profile.transport != TransportKind::RawTcp
                                || !profile.local_echo
                                || profile.port != 3333
                                || profile.proxy
                                    != (ProxySpec::HttpConnect {
                                        host: "127.0.0.1".into(),
                                        port,
                                    })
                            {
                                return Err("profile fields lost".into());
                            }
                            session = wb
                                .tabs
                                .last()
                                .map(|tab| tab.primary_view.read(cx).session.clone());
                            phase = 1;
                        }
                        1 if session.as_ref().is_some_and(|s| {
                            s.is_alive()
                                && s.snapshot()
                                    .rows
                                    .iter()
                                    .any(|r| r.text.contains("PROXY_READY"))
                        }) =>
                        {
                            session.as_ref().unwrap().send_raw(b"GUI_GO");
                            phase = 2;
                        }
                        2 if session.as_ref().is_some_and(|s| {
                            s.snapshot()
                                .rows
                                .iter()
                                .any(|r| r.text.contains("PROXY_REPLY"))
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
        .expect("GUI task did not finish")
        .expect("Proxy GUI test failed");
    server.join().unwrap().expect("Proxy fixture failed");
}

#[test]
#[ignore = "requires isolated X11"]
fn proxy_test_button_opens_tunnel_without_claiming_identity_verified() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || -> Result<(), String> {
        let (mut socket, _) = listener.accept().map_err(|e| e.to_string())?;
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .map_err(|e| e.to_string())?;
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut b = [0];
            socket.read_exact(&mut b).map_err(|e| e.to_string())?;
            request.push(b[0]);
        }
        if !request.starts_with(b"CONNECT target.invalid:3333 HTTP/1.1\r\n") {
            return Err("proxy test target mismatch".into());
        }
        socket
            .write_all(b"HTTP/1.1 200 OK\r\n\r\n")
            .map_err(|e| e.to_string())?;
        Ok(())
    });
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
            let mut phase = 0;
            let mut outcome = Err("proxy button test timed out".to_owned());
            for _ in 0..150 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if phase == 0 {
                    let _ = handle.update(app, |wb, _, cx| {
                        wb.draft_session_host = "target.invalid".into();
                        wb.draft_session_port = 3333;
                        wb.draft_proxy_kind = ProxyKind::HttpConnect;
                        wb.draft_proxy_host = "127.0.0.1".into();
                        wb.draft_proxy_port = port;
                        wb.open_modal_window(ActiveModal::NewSession, cx);
                    });
                    phase = 1;
                    continue;
                }
                let dialog = match handle.update(app, |wb, _, _| {
                    wb.dialog_window.as_ref().map(|(_, handle)| *handle)
                }) {
                    Ok(Some(handle)) => handle,
                    _ => continue,
                };
                let step = dialog.update(app, |dialog, _, cx| -> Result<bool, String> {
                    if phase == 1 {
                        dialog.test_proxy(cx);
                        phase = 2;
                        return Ok(false);
                    }
                    if !dialog.proxy_testing {
                        if !dialog
                            .proxy_test_message
                            .contains("identity was not verified")
                        {
                            return Err(format!(
                                "unexpected status: {}",
                                dialog.proxy_test_message
                            ));
                        }
                        return Ok(true);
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
        .expect("proxy test button failed");
    server.join().unwrap().expect("proxy fixture failed");
}

#[test]
#[ignore = "requires isolated X11"]
fn global_proxy_profile_inherits_without_direct_fallback() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || -> Result<(), String> {
        let (mut socket, _) = listener.accept().map_err(|e| e.to_string())?;
        socket
            .set_read_timeout(Some(Duration::from_secs(15)))
            .map_err(|e| e.to_string())?;
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            socket.read_exact(&mut byte).map_err(|e| e.to_string())?;
            request.push(byte[0]);
        }
        if !request.starts_with(b"CONNECT target.invalid:3333 HTTP/1.1\r\n") {
            return Err("proxy target mismatch".into());
        }
        socket
            .write_all(b"HTTP/1.1 200 OK\r\n\r\nPROXY_READY\r\n")
            .map_err(|e| e.to_string())?;
        let mut bytes = [0; 6];
        socket.read_exact(&mut bytes).map_err(|e| e.to_string())?;
        if &bytes != b"GUI_GO" {
            return Err(format!("unexpected input {bytes:?}"));
        }
        socket
            .write_all(b"PROXY_REPLY\r\n")
            .map_err(|e| e.to_string())?;
        std::thread::sleep(Duration::from_millis(500));
        Ok(())
    });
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
            let mut phase = 0;
            let mut session: Option<TerminalSessionHandle> = None;
            let mut outcome = Err("timed out waiting for Proxy GUI session".to_owned());
            for _ in 0..150 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    match phase {
                        0 => {
                            wb.layout.active_modal = Some(ActiveModal::ProxySettings);
                            wb.draft_proxy_kind = ProxyKind::HttpConnect;
                            wb.draft_proxy_host = "127.0.0.1".into();
                            wb.draft_proxy_port = port;
                            wb.save_global_proxy(cx);
                            let saved =
                                Workbench::settings_path().ok_or("missing workspace path")?;
                            let bytes = std::fs::read(saved).map_err(|e| e.to_string())?;
                            let saved: SavedSettings =
                                serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                            if saved.global_proxy
                                != (ProxySpec::HttpConnect {
                                    host: "127.0.0.1".into(),
                                    port,
                                })
                            {
                                return Err("global proxy did not persist".into());
                            }
                            wb.draft_session_name = "Proxy fixture".into();
                            wb.draft_session_host = "target.invalid".into();
                            wb.draft_session_port = 3333;
                            wb.draft_transport = TransportKind::RawTcp;
                            wb.draft_proxy_kind = ProxyKind::Global;
                            wb.draft_local_echo = true;
                            wb.submit_new_session_draft(cx);
                            let profile = wb
                                .explorer
                                .profiles
                                .iter()
                                .find(|p| p.name == "Proxy fixture")
                                .ok_or("profile not saved")?;
                            if profile.transport != TransportKind::RawTcp
                                || !profile.local_echo
                                || profile.port != 3333
                                || !profile.use_global_proxy
                                || profile.proxy != ProxySpec::None
                            {
                                return Err("profile fields lost".into());
                            }
                            session = wb
                                .tabs
                                .last()
                                .map(|tab| tab.primary_view.read(cx).session.clone());
                            phase = 1;
                        }
                        1 if session.as_ref().is_some_and(|s| {
                            s.is_alive()
                                && s.snapshot()
                                    .rows
                                    .iter()
                                    .any(|r| r.text.contains("PROXY_READY"))
                        }) =>
                        {
                            session.as_ref().unwrap().send_raw(b"GUI_GO");
                            phase = 2;
                        }
                        2 if session.as_ref().is_some_and(|s| {
                            s.snapshot()
                                .rows
                                .iter()
                                .any(|r| r.text.contains("PROXY_REPLY"))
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
        .expect("GUI task did not finish")
        .expect("Proxy GUI test failed");
    server.join().unwrap().expect("Proxy fixture failed");
}

#[test]
#[ignore = "requires isolated X11"]
fn authenticated_proxy_profile_prompts_and_exchanges_bytes() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || -> Result<(), String> {
        let (mut socket, _) = listener.accept().map_err(|e| e.to_string())?;
        socket
            .set_read_timeout(Some(Duration::from_secs(15)))
            .map_err(|e| e.to_string())?;
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            socket.read_exact(&mut byte).map_err(|e| e.to_string())?;
            request.push(byte[0]);
        }
        if !request.starts_with(b"CONNECT target.invalid:3333 HTTP/1.1\r\n") {
            return Err("proxy target mismatch".into());
        }
        if !request
            .windows(b"Proxy-Authorization: Basic dXNlcjpwYXNz\r\n".len())
            .any(|v| v == b"Proxy-Authorization: Basic dXNlcjpwYXNz\r\n")
        {
            return Err("missing proxy authentication".into());
        }
        socket
            .write_all(b"HTTP/1.1 200 OK\r\n\r\nPROXY_READY\r\n")
            .map_err(|e| e.to_string())?;
        let mut bytes = [0; 6];
        socket.read_exact(&mut bytes).map_err(|e| e.to_string())?;
        if &bytes != b"GUI_GO" {
            return Err(format!("unexpected input {bytes:?}"));
        }
        socket
            .write_all(b"PROXY_REPLY\r\n")
            .map_err(|e| e.to_string())?;
        std::thread::sleep(Duration::from_millis(500));
        Ok(())
    });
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
            let mut phase = 0;
            let mut session: Option<TerminalSessionHandle> = None;
            let mut outcome = Err("timed out waiting for Proxy GUI session".to_owned());
            for _ in 0..150 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let step = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    match phase {
                        0 => {
                            wb.draft_session_name = "Proxy fixture".into();
                            wb.draft_session_host = "target.invalid".into();
                            wb.draft_session_port = 3333;
                            wb.draft_transport = TransportKind::RawTcp;
                            wb.draft_proxy_kind = ProxyKind::HttpConnect;
                            wb.draft_proxy_host = "127.0.0.1".into();
                            wb.draft_proxy_port = port;
                            wb.draft_proxy_username = "user".into();
                            wb.draft_local_echo = true;
                            wb.submit_new_session_draft(cx);
                            let profile = wb
                                .explorer
                                .profiles
                                .iter()
                                .find(|p| p.name == "Proxy fixture")
                                .ok_or("profile not saved")?;
                            if profile.transport != TransportKind::RawTcp
                                || profile.proxy_username.as_deref() != Some("user")
                                || !profile.local_echo
                                || profile.port != 3333
                                || profile.proxy
                                    != (ProxySpec::HttpConnect {
                                        host: "127.0.0.1".into(),
                                        port,
                                    })
                            {
                                return Err("profile fields lost".into());
                            }
                            session = wb
                                .tabs
                                .last()
                                .map(|tab| tab.primary_view.read(cx).session.clone());
                            phase = 1;
                        }
                        1 if wb.ssh_password_prompt.is_some() => {
                            if !matches!(&wb.ssh_password_prompt.as_ref().unwrap().2.kind, SessionAuthPromptKind::ProxyPassword { username, .. } if username == "user") { return Err("wrong prompt".into()); }
                            wb.ssh_password.push_str("pass");
                            wb.respond_ssh_password(true, window, cx);
                            if !wb.ssh_password.is_empty() { return Err("password buffer was not cleared".into()); }
                            phase = 2;
                        }
                        2 if session.as_ref().is_some_and(|s| {
                            s.is_alive()
                                && s.snapshot()
                                    .rows
                                    .iter()
                                    .any(|r| r.text.contains("PROXY_READY"))
                        }) =>
                        {
                            session.as_ref().unwrap().send_raw(b"GUI_GO");
                            phase = 3;
                        }
                        3 if session.as_ref().is_some_and(|s| {
                            s.snapshot()
                                .rows
                                .iter()
                                .any(|r| r.text.contains("PROXY_REPLY"))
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
        .expect("GUI task did not finish")
        .expect("Proxy GUI test failed");
    server.join().unwrap().expect("Proxy fixture failed");
}

#[test]
#[ignore = "requires isolated X11"]
fn ssh_jump_form_validates_and_persists_route() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let result_task = result.clone();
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
            app.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let outcome =
                handle
                    .update(app, |wb, _, cx| -> Result<(), String> {
                        wb.draft_session_name = "Jump fixture".into();
                        wb.draft_transport = TransportKind::Ssh;
                        wb.draft_session_host = "target.invalid".into();
                        wb.draft_session_port = 22;
                        wb.draft_session_user = "final".into();
                        wb.draft_proxy_kind = ProxyKind::JumpHost;
                        wb.draft_ssh_jumps = vec![metroterm_session::SshJump {
                            host: "target.invalid".into(),
                            port: 22,
                            username: "a".into(),
                            auth: SshAuthPreference::Auto,
                            identity_file: None,
                            remember_password: false,
                            from_profile: false,
                        }];
                        wb.submit_new_session_draft(cx);
                        if wb
                            .explorer
                            .profiles
                            .iter()
                            .any(|p| p.name == "Jump fixture")
                        {
                            return Err("cycle incorrectly saved".into());
                        }
                        // A custom hop with a typed password keeps it out of the
                        // saved profile but records it for the first connection.
                        wb.jump_user = "carol".into();
                        wb.jump_host = "hop.invalid".into();
                        wb.jump_port = "2200".into();
                        wb.jump_auth = SshAuthPreference::Password;
                        wb.jump_password = zeroize::Zeroizing::new("hop-secret".into());
                        wb.jump_remember_password = false;
                        if !wb.add_jump_host_from_form().is_empty() {
                            return Err("custom hop rejected".into());
                        }
                        if wb.draft_jump_passwords.len() != 1
                            || wb.draft_jump_passwords[0].password.as_str() != "hop-secret"
                            || wb.draft_jump_passwords[0].host != "hop.invalid"
                        {
                            return Err("hop password not recorded".into());
                        }
                        if !wb.jump_password.is_empty() {
                            return Err("hop password not cleared from the form".into());
                        }
                        // Editing a hop loads it into the form and replaces it in
                        // place rather than appending a second copy.
                        wb.load_jump_form(0);
                        if wb.editing_jump_index != Some(0)
                            || wb.jump_user != "carol"
                            || wb.jump_host != "hop.invalid"
                            || wb.jump_port != "2200"
                            || wb.jump_auth != SshAuthPreference::Password
                        {
                            return Err("edit did not load the hop".into());
                        }
                        wb.jump_host = "edited.invalid".into();
                        wb.jump_port = "2222".into();
                        if !wb.add_jump_host_from_form().is_empty() {
                            return Err("edited hop rejected".into());
                        }
                        if wb.draft_ssh_jumps.len() != 1
                            || wb.draft_ssh_jumps[0].host != "edited.invalid"
                            || wb.draft_ssh_jumps[0].port != 2222
                            || wb.editing_jump_index.is_some()
                        {
                            return Err("edit did not replace the hop in place".into());
                        }
                        // The password typed for the old endpoint is not carried to
                        // the new endpoint.
                        if wb.draft_jump_passwords.iter().any(|entry| {
                            entry.host == "hop.invalid" || entry.host == "edited.invalid"
                        }) {
                            return Err("stale hop password kept after endpoint change".into());
                        }
                        // Hops added from an Explorer profile are not editable.
                        wb.draft_ssh_jumps.clear();
                        wb.draft_jump_passwords.clear();
                        wb.draft_ssh_jumps = vec![metroterm_session::SshJump {
                            host: "profile.invalid".into(),
                            port: 22,
                            username: "carol".into(),
                            auth: SshAuthPreference::Auto,
                            identity_file: None,
                            remember_password: false,
                            from_profile: true,
                        }];
                        wb.load_jump_form(0);
                        if wb.editing_jump_index.is_some() || !wb.jump_host.is_empty() {
                            return Err("profile hop opened the edit form".into());
                        }
                        // Multi-select dropdown reports a profile as added and a
                        // second toggle removes it again.
                        let mut profile = ConnectionProfile::local_default();
                        profile.transport = TransportKind::Ssh;
                        profile.name = "Toggle profile".into();
                        profile.host = "toggle.invalid".into();
                        profile.port = 2200;
                        profile.username = "dora".into();
                        if wb.jump_profile_added(&profile) {
                            return Err("fixture profile wrongly reported as added".into());
                        }
                        if !wb.toggle_jump_host_from_profile(&profile).is_empty()
                            || !wb.jump_profile_added(&profile)
                        {
                            return Err("profile toggle did not add the hop".into());
                        }
                        if !wb.toggle_jump_host_from_profile(&profile).is_empty()
                            || wb.jump_profile_added(&profile)
                        {
                            return Err("profile toggle did not remove the hop".into());
                        }
                        wb.draft_ssh_jumps.clear();
                        wb.draft_jump_passwords.clear();
                        wb.draft_ssh_jumps = vec![
                            metroterm_session::SshJump {
                                host: "127.0.0.1".into(),
                                port: 1,
                                username: "alice".into(),
                                auth: SshAuthPreference::Agent,
                                identity_file: None,
                                remember_password: false,
                                from_profile: false,
                            },
                            metroterm_session::SshJump {
                                host: "::1".into(),
                                port: 2,
                                username: "bob".into(),
                                auth: SshAuthPreference::PrivateKey,
                                identity_file: Some("~/.ssh/id_hop".into()),
                                remember_password: false,
                                from_profile: false,
                            },
                        ];
                        wb.submit_new_session_draft(cx);
                        let profile = wb
                            .explorer
                            .profiles
                            .iter()
                            .find(|p| p.name == "Jump fixture")
                            .ok_or("route not saved")?;
                        if profile.ssh_jumps.len() != 2
                            || profile.ssh_jumps[1].host != "::1"
                            || profile.ssh_jumps[1].auth != SshAuthPreference::PrivateKey
                        {
                            return Err("route fields lost".into());
                        }
                        let json = serde_json::to_string(profile).map_err(|e| e.to_string())?;
                        let restored: ConnectionProfile =
                            serde_json::from_str(&json).map_err(|e| e.to_string())?;
                        if restored.ssh_jumps != profile.ssh_jumps {
                            return Err("route JSON roundtrip failed".into());
                        }
                        for tab in &wb.tabs {
                            tab.primary_view.read(cx).session.shutdown();
                        }
                        Ok(())
                    })
                    .map_err(|e| e.to_string())
                    .and_then(|x| x);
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
        .expect("jump form failed");
}

#[test]
#[ignore = "requires isolated X11"]
fn authenticated_proxy_test_button_clears_password_and_opens_tunnel() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || -> Result<(), String> {
        let (mut socket, _) = listener.accept().map_err(|e| e.to_string())?;
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .map_err(|e| e.to_string())?;
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut b = [0];
            socket.read_exact(&mut b).map_err(|e| e.to_string())?;
            request.push(b[0]);
        }
        if !request.starts_with(b"CONNECT target.invalid:3333 HTTP/1.1\r\n") {
            return Err("proxy test target mismatch".into());
        }
        if !request
            .windows(b"Proxy-Authorization: Basic dXNlcjpwYXNz\r\n".len())
            .any(|v| v == b"Proxy-Authorization: Basic dXNlcjpwYXNz\r\n")
        {
            return Err("proxy test omitted authentication".into());
        }
        socket
            .write_all(b"HTTP/1.1 200 OK\r\n\r\n")
            .map_err(|e| e.to_string())?;
        Ok(())
    });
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
            let mut phase = 0;
            let mut outcome = Err("proxy button test timed out".to_owned());
            for _ in 0..150 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if phase == 0 {
                    let _ = handle.update(app, |wb, _, cx| {
                        wb.draft_session_host = "target.invalid".into();
                        wb.draft_session_port = 3333;
                        wb.draft_proxy_kind = ProxyKind::HttpConnect;
                        wb.draft_proxy_host = "127.0.0.1".into();
                        wb.draft_proxy_port = port;
                        wb.open_modal_window(ActiveModal::NewSession, cx);
                        wb.draft_proxy_username = "user".into();
                        wb.proxy_test_password.push_str("pass");
                    });
                    phase = 1;
                    continue;
                }
                let dialog = match handle.update(app, |wb, _, _| {
                    wb.dialog_window.as_ref().map(|(_, handle)| *handle)
                }) {
                    Ok(Some(handle)) => handle,
                    _ => continue,
                };
                let step = dialog.update(app, |dialog, _, cx| -> Result<bool, String> {
                    if phase == 1 {
                        dialog.test_proxy(cx);
                        if !dialog.workbench.read(cx).proxy_test_password.is_empty() {
                            return Err("test password not cleared".into());
                        }
                        phase = 2;
                        return Ok(false);
                    }
                    if !dialog.proxy_testing {
                        if !dialog
                            .proxy_test_message
                            .contains("identity was not verified")
                        {
                            return Err(format!(
                                "unexpected status: {}",
                                dialog.proxy_test_message
                            ));
                        }
                        return Ok(true);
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
        .expect("proxy test button failed");
    server.join().unwrap().expect("proxy fixture failed");
}

#[test]
#[ignore = "requires isolated X11"]
fn global_proxy_test_uses_target_and_keeps_password_for_save() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || -> Result<(), String> {
        let (mut socket, _) = listener.accept().map_err(|e| e.to_string())?;
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .map_err(|e| e.to_string())?;
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut b = [0];
            socket.read_exact(&mut b).map_err(|e| e.to_string())?;
            request.push(b[0]);
        }
        if !request.starts_with(b"CONNECT target.invalid:3333 HTTP/1.1\r\n") {
            return Err("proxy test target mismatch".into());
        }
        if !request
            .windows(b"Proxy-Authorization: Basic dXNlcjpwYXNz\r\n".len())
            .any(|v| v == b"Proxy-Authorization: Basic dXNlcjpwYXNz\r\n")
        {
            return Err("proxy test omitted authentication".into());
        }
        socket
            .write_all(b"HTTP/1.1 200 OK\r\n\r\n")
            .map_err(|e| e.to_string())?;
        Ok(())
    });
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
            let mut phase = 0;
            let mut outcome = Err("proxy button test timed out".to_owned());
            for _ in 0..150 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if phase == 0 {
                    let _ = handle.update(app, |wb, _, cx| {
                        wb.open_modal_window(ActiveModal::ProxySettings, cx);
                        wb.global_proxy_test_target = "http://target.invalid:3333/probe".into();
                        wb.draft_proxy_kind = ProxyKind::HttpConnect;
                        wb.draft_proxy_host = "127.0.0.1".into();
                        wb.draft_proxy_port = port;
                        wb.draft_proxy_username = "user".into();
                        wb.proxy_test_password.push_str("pass");
                    });
                    phase = 1;
                    continue;
                }
                let dialog = match handle.update(app, |wb, _, _| {
                    wb.dialog_window.as_ref().map(|(_, handle)| *handle)
                }) {
                    Ok(Some(handle)) => handle,
                    _ => continue,
                };
                let step = dialog.update(app, |dialog, _, cx| -> Result<bool, String> {
                    if phase == 1 {
                        dialog.test_proxy(cx);
                        if dialog.workbench.read(cx).proxy_test_password.as_str() != "pass" {
                            return Err(
                                "global test unexpectedly discarded the draft password".into()
                            );
                        }
                        phase = 2;
                        return Ok(false);
                    }
                    if !dialog.proxy_testing {
                        if !dialog
                            .proxy_test_message
                            .contains("identity was not verified")
                        {
                            return Err(format!(
                                "unexpected status: {}",
                                dialog.proxy_test_message
                            ));
                        }
                        return Ok(true);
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
        .expect("proxy test button failed");
    server.join().unwrap().expect("proxy fixture failed");
}

#[test]
#[ignore = "requires isolated X11"]
fn proxy_test_button_targets_session_endpoint() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || -> Result<(), String> {
        let (mut socket, _) = listener.accept().map_err(|e| e.to_string())?;
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .map_err(|e| e.to_string())?;
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut b = [0];
            socket.read_exact(&mut b).map_err(|e| e.to_string())?;
            request.push(b[0]);
        }
        if !request.starts_with(b"CONNECT hop.invalid:4444 HTTP/1.1\r\n") {
            return Err("proxy test target mismatch".into());
        }
        socket
            .write_all(b"HTTP/1.1 200 OK\r\n\r\n")
            .map_err(|e| e.to_string())?;
        Ok(())
    });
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
            let mut phase = 0;
            let mut outcome = Err("proxy button test timed out".to_owned());
            for _ in 0..150 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if phase == 0 {
                    let _ = handle.update(app, |wb, _, cx| {
                        wb.draft_session_host = "target.invalid".into();
                        wb.draft_session_port = 3333;
                        wb.draft_transport = TransportKind::Ssh;
                        wb.draft_proxy_kind = ProxyKind::HttpConnect;
                        wb.draft_proxy_host = "127.0.0.1".into();
                        wb.draft_proxy_port = port;
                        wb.open_modal_window(ActiveModal::NewSession, cx);
                    });
                    phase = 1;
                    continue;
                }
                let dialog = match handle.update(app, |wb, _, _| {
                    wb.dialog_window.as_ref().map(|(_, handle)| *handle)
                }) {
                    Ok(Some(handle)) => handle,
                    _ => continue,
                };
                let step = dialog.update(app, |dialog, _, cx| -> Result<bool, String> {
                    if phase == 1 {
                        dialog.test_proxy(cx);
                        phase = 2;
                        return Ok(false);
                    }
                    if !dialog.proxy_testing {
                        if !dialog
                            .proxy_test_message
                            .contains("identity was not verified")
                        {
                            return Err(format!(
                                "unexpected status: {}",
                                dialog.proxy_test_message
                            ));
                        }
                        return Ok(true);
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
        .expect("proxy test button failed");
    server.join().unwrap().expect("proxy fixture failed");
}

#[test]
#[ignore = "requires isolated X11"]
fn default_and_active_session_settings_are_isolated_and_persisted() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let result_task = result.clone();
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
            app.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let outcome = handle
                .update(app, |wb, window, cx| -> Result<(), String> {
                    let tab_count = wb.tabs.len();
                    wb.execute_top_menu_code(232, window, cx);
                    if !wb.editing_defaults {
                        return Err("default settings menu did not open template".into());
                    }
                    wb.draft_transport = TransportKind::Ssh;
                    wb.draft_identity_file = "~/.ssh/test_key".into();
                    wb.submit_new_session_draft(cx);
                    if wb
                        .default_session
                        .as_ref()
                        .and_then(|p| p.ssh_identity_file.as_deref())
                        != Some("~/.ssh/test_key")
                    {
                        return Err("default key path not saved".into());
                    }
                    wb.open_default_session_settings(cx);
                    if wb.draft_identity_file != "~/.ssh/test_key" {
                        return Err("default key path not restored".into());
                    }
                    wb.draft_transport = TransportKind::Telnet;
                    wb.draft_session_host.clear();
                    wb.draft_session_port = 2323;
                    wb.draft_default_ssh_port = 2222;
                    wb.draft_default_shell = "/bin/sh".into();
                    wb.draft_local_echo = true;
                    wb.submit_new_session_draft(cx);
                    if wb.tabs.len() != tab_count || wb.editing_defaults {
                        return Err("saving defaults opened a session or left edit state".into());
                    }
                    let saved: SavedSettings = serde_json::from_slice(
                        &std::fs::read(Workbench::settings_path().ok_or("missing workspace path")?)
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?;
                    let template = saved.default_session.ok_or("defaults were not persisted")?;
                    if template.transport != TransportKind::Telnet
                        || template.port != 2323
                        || !template.host.is_empty()
                        || !template.local_echo
                        || template.ssh_identity_file.as_deref() != Some("~/.ssh/test_key")
                        || saved.default_ssh_port != Some(2222)
                        || saved.default_shell.as_deref() != Some("/bin/sh")
                    {
                        return Err("default template changed".into());
                    }
                    wb.open_default_session_settings(cx);
                    wb.draft_session_port = 9999;
                    wb.close_modal_window(cx);
                    if wb.default_session.as_ref().map(|p| p.port) != Some(2323) {
                        return Err("cancel changed defaults".into());
                    }
                    wb.reset_session_draft();
                    if wb.draft_transport != TransportKind::Telnet
                        || wb.draft_session_port != 2323
                        || !wb.draft_local_echo
                    {
                        return Err("new-session draft did not inherit defaults".into());
                    }
                    let local = wb
                        .explorer
                        .profiles
                        .iter()
                        .find(|p| p.id == "conn-local-shell")
                        .cloned()
                        .ok_or("local profile missing")?;
                    wb.spawn_tab_from_profile(local, cx);
                    let before = wb.tabs[wb.active_tab_idx]
                        .primary_view
                        .read(cx)
                        .session
                        .profile
                        .clone();
                    wb.execute_top_menu_code(231, window, cx);
                    if wb.editing_profile_id.as_deref() != Some(before.id.as_str()) {
                        return Err("active settings did not select active profile".into());
                    }
                    wb.draft_session_host = "/bin/sh".into();
                    wb.submit_new_session_draft(cx);
                    let current = &wb.tabs[wb.active_tab_idx]
                        .primary_view
                        .read(cx)
                        .session
                        .profile;
                    if current.shell != before.shell {
                        return Err("editing changed live session identity".into());
                    }
                    let saved = wb
                        .explorer
                        .profiles
                        .iter()
                        .find(|p| p.id == before.id)
                        .ok_or("active profile missing")?;
                    if saved.shell.as_deref() != Some("/bin/sh") {
                        return Err("active profile edit not saved".into());
                    }
                    let restarted = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                    let restored = restarted.read(cx);
                    if restored.draft_transport != TransportKind::Telnet
                        || restored.draft_session_port != 2323
                        || !restored.draft_local_echo
                        || restored.draft_identity_file != "~/.ssh/test_key"
                        || restored.default_ssh_port != 2222
                        || restored.default_shell != "/bin/sh"
                    {
                        return Err("defaults not restored after restart".into());
                    }
                    for tab in &restored.tabs {
                        tab.primary_view.read(cx).session.shutdown();
                    }
                    for tab in &wb.tabs {
                        tab.primary_view.read(cx).session.shutdown();
                    }
                    Ok(())
                })
                .map_err(|e| e.to_string())
                .and_then(|x| x);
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
        .expect("session settings test failed");
}

#[test]
#[ignore = "requires isolated X11"]
fn invalid_session_fields_are_not_saved_or_connected() {
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let result_task = result.clone();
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
                .timer(Duration::from_millis(100))
                .await;
            let outcome = handle
                .update(app, |wb, _, cx| -> Result<(), String> {
                    let profiles = wb.explorer.profiles.len();
                    let tabs = wb.tabs.len();
                    let check = |wb: &mut Workbench,
                                 expected: &str,
                                 cx: &mut Context<Workbench>|
                     -> Result<(), String> {
                        wb.submit_new_session_draft(cx);
                        if !wb.status_message.contains(expected) {
                            return Err(format!("expected {expected}, got {}", wb.status_message));
                        }
                        if wb.explorer.profiles.len() != profiles || wb.tabs.len() != tabs {
                            return Err("invalid session was saved or opened".into());
                        }
                        Ok(())
                    };
                    wb.draft_session_name = "invalid".into();
                    wb.draft_transport = TransportKind::Ssh;
                    wb.draft_session_host.clear();
                    check(wb, "SSH host", cx)?;
                    wb.draft_session_host = "server".into();
                    wb.draft_session_user.clear();
                    check(wb, "SSH username", cx)?;
                    wb.draft_session_user = "user".into();
                    wb.draft_session_port = 0;
                    check(wb, "port", cx)?;
                    wb.draft_session_port = 22;
                    wb.draft_session_host = "bad host".into();
                    check(wb, "whitespace", cx)?;
                    wb.draft_transport = TransportKind::Serial;
                    wb.draft_session_host.clear();
                    check(wb, "serial device", cx)?;
                    wb.draft_session_host = "/dev/tty-test".into();
                    wb.draft_serial.baud_rate = 0;
                    check(wb, "baud rate", cx)?;
                    wb.draft_transport = TransportKind::RawTcp;
                    wb.draft_session_host = "server".into();
                    wb.draft_session_port = 22;
                    wb.draft_proxy_kind = ProxyKind::HttpConnect;
                    wb.draft_proxy_host = "proxy".into();
                    wb.draft_proxy_port = 8080;
                    wb.draft_proxy_username = "user:secret".into();
                    check(wb, "proxy username", cx)?;
                    for tab in &wb.tabs {
                        tab.primary_view.read(cx).session.shutdown();
                    }
                    Ok(())
                })
                .map_err(|e| e.to_string())
                .and_then(|x| x);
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
        .expect("validation test failed");
}

#[test]
#[ignore = "requires isolated X11 and an unlocked Secret Service"]
fn global_proxy_password_saves_to_keyring_and_restores_without_plaintext() {
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", home.path()) };
    let output = Arc::new(Mutex::new(None::<Result<(), String>>));
    let result = output.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    show: true,
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, false, cx)),
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut started = false;
            let mut outcome = Err("global proxy save timed out".to_owned());
            for _ in 0..250 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let r = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    if !started {
                        wb.layout.active_modal = Some(ActiveModal::ProxySettings);
                        wb.draft_proxy_kind = ProxyKind::HttpConnect;
                        wb.draft_proxy_host = "proxy.fixture".into();
                        wb.draft_proxy_port = 8080;
                        wb.draft_proxy_username = "fixture-user".into();
                        wb.draft_proxy_remember_password = true;
                        wb.proxy_test_password
                            .push_str("fixture-password-never-real");
                        wb.save_global_proxy(cx);
                        started = true;
                        return Ok(false);
                    }
                    if wb.global_proxy_saving {
                        return Ok(false);
                    }
                    if std::env::var_os("METROTERM_EXPECT_NO_STORE").is_some() {
                        if wb.global_proxy != ProxySpec::None
                            || wb.global_proxy_credential_id.is_some()
                            || wb.layout.active_modal != Some(ActiveModal::ProxySettings)
                            || !wb.status_message.contains("credential store")
                        {
                            return Err(format!(
                                "credential-store failure did not fail closed: {}",
                                wb.status_message
                            ));
                        }
                        for path in [Workbench::persistence_path(), Workbench::settings_path()]
                            .into_iter()
                            .flatten()
                            .filter(|path| path.exists())
                        {
                            let json = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
                            if json.contains("fixture-password-never-real") {
                                return Err("plaintext leaked into configuration".into());
                            }
                        }
                        return Ok(true);
                    }
                    let id = wb
                        .global_proxy_credential_id
                        .clone()
                        .ok_or_else(|| format!("save failed: {}", wb.status_message))?;
                    if id.len() != 32 || !wb.proxy_test_password.is_empty() {
                        return Err("credential state incorrect".into());
                    }
                    for path in [Workbench::persistence_path(), Workbench::settings_path()]
                        .into_iter()
                        .flatten()
                    {
                        let json = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
                        if json.contains("fixture-password-never-real") {
                            return Err("plaintext leaked into configuration".into());
                        }
                    }
                    let restored = cx.new(|cx| Workbench::new(MetroThemeMode::Light, false, cx));
                    restored.update(cx, |wb, cx| {
                        assert!(wb.restore_workspaces(cx));
                        assert_eq!(wb.global_proxy_credential_id.as_deref(), Some(id.as_str()));
                        assert_eq!(wb.global_proxy_username.as_deref(), Some("fixture-user"));
                        assert_eq!(
                            wb.global_proxy,
                            ProxySpec::HttpConnect {
                                host: "proxy.fixture".into(),
                                port: 8080
                            }
                        );
                    });
                    Ok(true)
                });
                match r {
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
            *result.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    output
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("secure global proxy round trip");
}

#[test]
#[ignore = "requires isolated X11, a window manager and xdotool"]
fn global_proxy_scrollbar_and_fixed_footer_support_mouse() {
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", home.path()) };
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(30.0), px(30.0)),
                        size(px(1100.0), px(800.0)),
                    ))),
                    show: true,
                    ..Default::default()
                },
                |window, cx| {
                    let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                    wb.update(cx, |wb, cx| wb.observe_popup_parent(window, cx));
                    wb
                },
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut ticks = 0;
            let mut footer = None;
            let mut outcome = Err("proxy scroll GUI timed out".to_owned());
            for _ in 0..300 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    match phase {
                        0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                            wb.open_modal_window(ActiveModal::ProxySettings, cx);
                            wb.draft_proxy_kind = ProxyKind::Socks5;
                            wb.draft_proxy_host = "fixture.invalid".into();
                            cx.notify();
                            phase = 1;
                        }
                        1 => {
                            ticks += 1;
                            if ticks == 2 {
                                let found = std::process::Command::new("xdotool")
                                    .args(["search", "--onlyvisible", "--name", "^PROXY$"])
                                    .output()
                                    .map_err(|e| e.to_string())?;
                                let windows =
                                    String::from_utf8(found.stdout).map_err(|e| e.to_string())?;
                                let id = windows.lines().last().ok_or("proxy window not found")?;
                                if !std::process::Command::new("xdotool")
                                    .args(["windowsize", "--sync", id, "486", "320"])
                                    .status()
                                    .map_err(|e| e.to_string())?
                                    .success()
                                {
                                    return Err("could not resize proxy dialog".into());
                                }
                            }
                            if ticks < 10 {
                                return Ok(false);
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("dialog missing")?;
                            dialog
                                .update(cx, |dlg, window, _| -> Result<(), String> {
                                    let max = f32::from(dlg.scroll_handle.max_offset().y);
                                    if max < 10.0 {
                                        return Err(format!("expected overflow, max={max}"));
                                    }
                                    let b = dlg.scroll_handle.bounds();
                                    let save = dlg
                                        .preferences_save_bounds
                                        .get()
                                        .ok_or("save bounds missing")?;
                                    if save.origin.y < b.origin.y + b.size.height {
                                        return Err("footer overlaps content".into());
                                    }
                                    footer = Some(save);
                                    mouse_command(
                                        window,
                                        b.center().x,
                                        b.center().y,
                                        &["click", "--repeat", "12", "5"],
                                    )?;
                                    Ok(())
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 2;
                        }
                        2 => {
                            let (_, dialog) = wb.dialog_window.ok_or("dialog missing")?;
                            dialog
                                .update(cx, |dlg, window, _| -> Result<(), String> {
                                    let max = f32::from(dlg.scroll_handle.max_offset().y);
                                    let offset = f32::from(dlg.scroll_handle.offset().y);
                                    if (offset + max).abs() > 2.0 {
                                        return Err(format!(
                                            "wheel did not reach bottom: {offset}/{max}"
                                        ));
                                    }
                                    if Some(
                                        dlg.preferences_save_bounds.get().ok_or("save missing")?,
                                    ) != footer
                                    {
                                        return Err("footer moved when scrolling".into());
                                    }
                                    let b = dlg.scroll_handle.bounds();
                                    let geo = create_scrollbar_geometry(
                                        f32::from(b.size.height),
                                        max,
                                        offset,
                                    );
                                    mouse_command(
                                        window,
                                        b.origin.x + b.size.width - px(7.0),
                                        b.origin.y + px(geo.thumb_start + geo.thumb_size * 0.5),
                                        &["mousedown", "1"],
                                    )?;
                                    Ok(())
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 3;
                        }
                        3 => {
                            let (_, dialog) = wb.dialog_window.ok_or("dialog missing")?;
                            dialog
                                .update(cx, |dlg, window, _| -> Result<(), String> {
                                    if dlg.settings_scroll_drag.is_none() {
                                        return Err("thumb did not start dragging".into());
                                    }
                                    let b = dlg.scroll_handle.bounds();
                                    mouse_command(
                                        window,
                                        b.origin.x + b.size.width - px(7.0),
                                        b.origin.y + px(2.0),
                                        &[],
                                    )?;
                                    Ok(())
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 4;
                        }
                        4 => {
                            let (_, dialog) = wb.dialog_window.ok_or("dialog missing")?;
                            dialog
                                .update(cx, |dlg, window, _| -> Result<(), String> {
                                    let offset = f32::from(dlg.scroll_handle.offset().y);
                                    if offset.abs() > 3.0 {
                                        return Err(format!("drag did not reach top: {offset}"));
                                    }
                                    if Some(
                                        dlg.preferences_save_bounds.get().ok_or("save missing")?,
                                    ) != footer
                                    {
                                        return Err("footer moved during drag".into());
                                    }
                                    let cancel = dlg
                                        .preferences_cancel_bounds
                                        .get()
                                        .ok_or("cancel missing")?
                                        .center();
                                    mouse_command(
                                        window,
                                        cancel.x,
                                        cancel.y,
                                        &["mouseup", "1", "click", "1"],
                                    )?;
                                    Ok(())
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 5;
                        }
                        5 if wb.dialog_window.is_none() => {
                            if wb.global_proxy != ProxySpec::None {
                                return Err("cancel saved proxy".into());
                            }
                            wb.open_modal_window(ActiveModal::ProxySettings, cx);
                            wb.draft_proxy_kind = ProxyKind::Socks5;
                            wb.draft_proxy_host = "fixture.invalid".into();
                            cx.notify();
                            ticks = 0;
                            phase = 6;
                        }
                        6 => {
                            ticks += 1;
                            if ticks < 10 {
                                return Ok(false);
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("dialog missing")?;
                            dialog
                                .update(cx, |dlg, window, _| -> Result<(), String> {
                                    let save = dlg
                                        .preferences_save_bounds
                                        .get()
                                        .ok_or("save missing")?
                                        .center();
                                    mouse_command(window, save.x, save.y, &["click", "1"])
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 7;
                        }
                        7 if wb.dialog_window.is_none() => {
                            if wb.global_proxy
                                != (ProxySpec::Socks5 {
                                    host: "fixture.invalid".into(),
                                    port: 1080,
                                })
                            {
                                return Err("save did not apply proxy".into());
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
            *output.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("missing GUI result")
        .expect("proxy scroll test failed");
}

fn mouse_command(window: &Window, x: Pixels, y: Pixels, action: &[&str]) -> Result<(), String> {
    let origin = window.bounds().origin;
    let x = f32::from(origin.x + x).round().to_string();
    let y = f32::from(origin.y + y).round().to_string();
    let status = std::process::Command::new("xdotool")
        .args(["mousemove", "--sync", &x, &y])
        .args(action)
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("xdotool failed: {status}"))
    }
}

#[test]
#[ignore = "requires isolated X11"]
fn global_proxy_without_remember_saves_account_but_not_password() {
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", home.path()) };
    let output = Arc::new(Mutex::new(None::<Result<(), String>>));
    let result = output.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    show: true,
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, false, cx)),
            )
            .unwrap();
        app.spawn(async move |app| {
            let outcome = handle
                .update(app, |wb, _, cx| -> Result<(), String> {
                    wb.layout.active_modal = Some(ActiveModal::ProxySettings);
                    wb.draft_proxy_kind = ProxyKind::HttpConnect;
                    wb.draft_proxy_host = "proxy.fixture".into();
                    wb.draft_proxy_port = 8080;
                    wb.draft_proxy_username = "fixture-user".into();
                    wb.draft_proxy_remember_password = false;
                    wb.proxy_test_password
                        .push_str("fixture-password-never-real");
                    wb.save_global_proxy(cx);
                    if wb.global_proxy
                        != (ProxySpec::HttpConnect {
                            host: "proxy.fixture".into(),
                            port: 8080,
                        })
                        || wb.global_proxy_username.as_deref() != Some("fixture-user")
                        || wb.global_proxy_credential_id.is_some()
                        || !wb.proxy_test_password.is_empty()
                    {
                        return Err("unremembered settings were not saved safely".into());
                    }
                    for path in [Workbench::persistence_path(), Workbench::settings_path()]
                        .into_iter()
                        .flatten()
                    {
                        let json = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
                        if json.contains("fixture-password-never-real") {
                            return Err("password leaked into config".into());
                        }
                    }
                    Ok(())
                })
                .map_err(|e| e.to_string())
                .and_then(|x| x);
            *result.lock().unwrap() = Some(outcome);
            app.update(|app| app.quit());
        })
        .detach();
    });
    output
        .lock()
        .unwrap()
        .take()
        .expect("missing GUI result")
        .expect("unremembered save failed");
}

#[test]
#[ignore = "requires isolated X11, a window manager and xdotool"]
fn global_proxy_empty_host_focus_and_no_proxy_clears_focus() {
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", home.path()) };
    let output = Arc::new(Mutex::new(None::<Result<(), String>>));
    let result = output.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    show: true,
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, false, cx)),
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let mut wait = 0;
            let mut outcome = Err("proxy focus GUI timed out".to_owned());
            for _ in 0..200 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    match phase {
                        0 => {
                            wb.open_modal_window(ActiveModal::ProxySettings, cx);
                            phase = 1;
                        }
                        1 => {
                            wait += 1;
                            // The dialog needs its first full paint before the
                            // synthetic xdotool click can hit the kind dropdown.
                            if wait < 25 {
                                return Ok(false);
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("dialog missing")?;
                            dialog
                                .update(cx, |_, window, _| {
                                    mouse_command(window, px(243.0), px(61.0), &["click", "1"])
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 2;
                        }
                        2 => {
                            if wb.draft_proxy_kind != ProxyKind::Socks5 {
                                return Err("SOCKS5 selection failed".into());
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("dialog missing")?;
                            dialog
                                .update(cx, |_, window, _| {
                                    mouse_command(window, px(90.0), px(128.0), &["click", "1"])
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 3;
                        }
                        3 => {
                            if wb.active_input != ActiveTextInput::NewSessionProxyHost {
                                return Err(format!(
                                    "empty host did not focus: input={:?} host={:?} kind={:?}",
                                    wb.active_input, wb.draft_proxy_host, wb.draft_proxy_kind
                                ));
                            }
                            // The caret blinks on a 530 ms tick; wait for an
                            // "on" phase instead of sampling once.
                            if !wb.input_caret_on {
                                return Ok(false);
                            }
                            let status = std::process::Command::new("xdotool")
                                .args(["type", "--clearmodifiers", "proxy.fixture"])
                                .status()
                                .map_err(|e| e.to_string())?;
                            if !status.success() {
                                return Err("typing failed".into());
                            }
                            phase = 4;
                        }
                        4 => {
                            if wb.draft_proxy_host != "proxy.fixture" {
                                return Err(format!("host input failed: {}", wb.draft_proxy_host));
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("dialog missing")?;
                            dialog
                                .update(cx, |_, window, _| {
                                    mouse_command(window, px(90.0), px(61.0), &["click", "1"])
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 5;
                        }
                        5 => {
                            if wb.draft_proxy_kind != ProxyKind::None
                                || wb.active_input != ActiveTextInput::None
                            {
                                return Err("NO PROXY did not clear host focus".into());
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("dialog missing")?;
                            dialog
                                .update(cx, |_, window, _| {
                                    mouse_command(window, px(90.0), px(128.0), &["click", "1"])
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 6;
                        }
                        6 => {
                            if wb.active_input != ActiveTextInput::None
                                || wb.draft_proxy_host != "proxy.fixture"
                            {
                                return Err("hidden host remained interactive".into());
                            }
                            let (_, dialog) = wb.dialog_window.ok_or("dialog missing")?;
                            dialog
                                .update(cx, |_, window, _| {
                                    mouse_command(window, px(243.0), px(61.0), &["click", "1"])
                                })
                                .map_err(|e| e.to_string())??;
                            phase = 7;
                        }
                        7 => {
                            if wb.draft_proxy_kind != ProxyKind::Socks5
                                || wb.draft_proxy_host != "proxy.fixture"
                            {
                                return Err("switching modes lost the proxy draft".into());
                            }
                            return Ok(true);
                        }
                        _ => unreachable!(),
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
            *output.lock().unwrap() = Some(outcome);
            app.update(|cx| cx.quit());
        })
        .detach();
    });
    result
        .lock()
        .unwrap()
        .take()
        .expect("GUI result")
        .expect("proxy focus and mode switching");
}

#[test]
fn resize_corners_use_diagonal_resize_styles() {
    // NW/SE corners share one diagonal style; NE/SW share the other. The Linux
    // backend resolves the style to the theme's per-corner glyph using the
    // pointer position (see vendor/gpui-pre-linux), so the four corners still
    // show the correct corner cursor.
    assert!(matches!(
        Workbench::resize_edge_cursor(ResizeEdge::TopLeft),
        CursorStyle::ResizeUpLeftDownRight
    ));
    assert!(matches!(
        Workbench::resize_edge_cursor(ResizeEdge::BottomRight),
        CursorStyle::ResizeUpLeftDownRight
    ));
    assert!(matches!(
        Workbench::resize_edge_cursor(ResizeEdge::TopRight),
        CursorStyle::ResizeUpRightDownLeft
    ));
    assert!(matches!(
        Workbench::resize_edge_cursor(ResizeEdge::BottomLeft),
        CursorStyle::ResizeUpRightDownLeft
    ));
}

#[test]
#[cfg(target_os = "linux")]
fn linux_resize_edges_use_directional_system_cursors() {
    assert!(matches!(
        Workbench::resize_edge_cursor(ResizeEdge::Left),
        CursorStyle::ResizeLeft
    ));
    assert!(matches!(
        Workbench::resize_edge_cursor(ResizeEdge::Right),
        CursorStyle::ResizeRight
    ));
    assert!(matches!(
        Workbench::resize_edge_cursor(ResizeEdge::Top),
        CursorStyle::ResizeUp
    ));
    assert!(matches!(
        Workbench::resize_edge_cursor(ResizeEdge::Bottom),
        CursorStyle::ResizeDown
    ));
}
