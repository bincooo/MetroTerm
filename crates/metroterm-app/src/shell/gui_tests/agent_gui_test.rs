//! Real X11, local PTY and fake foreground agent integration.
use super::*;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};

#[test]
#[ignore = "requires isolated X11 and real local PTY"]
fn hidden_agent_turn_becomes_done_and_restoring_marks_it_idle() {
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("codex");
    std::fs::write(&fake, "#!/bin/sh\nprintf '\\033]0;Codex\\007'\nread -r input\nsleep 1\nprintf '\\033]0;⠋ Codex\\007'\nsleep 1\nprintf '\\033]0;Codex\\007'\nsleep 8\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    use metroterm_mcp::{McpConfig, bridge::UiBridge, runtime::McpRuntime};
    use std::io::{Read, Write};
    use std::sync::mpsc;
    const TOKEN: &str = "abcdefghijklmnopqrstuvwxyzABCDEF";
    let reserved = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = reserved.local_addr().unwrap().port();
    drop(reserved);
    let (bridge, receiver) = UiBridge::new();
    let mut runtime = McpRuntime::start(
        McpConfig {
            enabled: true,
            port,
            token: TOKEN.into(),
            allow_write: false,
        },
        bridge,
    )
    .unwrap();
    let result = Arc::new(Mutex::new(None::<Result<(), String>>));
    let output = result.clone();
    crate::desktop_application().run(move |app| {
        let handle = app
            .open_window(
                WindowOptions {
                    show: true,
                    ..Default::default()
                },
                |window, cx| {
                    let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                    wb.update(cx, |wb, cx| wb.observe_popup_parent(window, cx));
                    wb.update(cx, |_, cx| Workbench::mcp_attach_read_bridge(receiver, cx));
                    wb
                },
            )
            .unwrap();
        app.spawn(async move |app| {
            let mut phase = 0;
            let (tx, rx) = mpsc::channel();
            let mut outcome = Err("timed out".to_owned());
            for _ in 0..200 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let r = handle.update(app, |wb, window, cx| -> Result<bool, String> {
                    let session = wb.tabs[0].primary_view.read(cx).session.clone();
                    match phase {
                        0 if session.is_alive() && window.is_visible() => {
                            wb.agent_sound = crate::shell::agent::AgentSound::Off;
                            session.send_raw(format!("{}\r", fake.display()).into_bytes());
                            phase = 1;
                        }
                        1 if session
                            .agent_status()
                            .is_some_and(|s| s.id == "codex" && s.state == "idle") =>
                        {
                            let id = wb.tabs[0].id.clone();
                            let status = wb.mcp_read(
                                metroterm_mcp::bridge::ReadOperation::AgentStatus {
                                    id: id.clone(),
                                },
                                cx,
                            );
                            if status["agent"]["id"] != "codex"
                                || status["agent"]["state"] != "idle"
                                || !status["generation"].is_number()
                            {
                                return Err(format!("bad MCP agent status: {status}"));
                            }
                            wb.lock_view = Some(LockView::Locked);
                            if wb.mcp_read(
                                metroterm_mcp::bridge::ReadOperation::AgentStatus { id },
                                cx,
                            )["error"]
                                != "Workbench locked"
                            {
                                return Err("locked MCP agent status was exposed".into());
                            }
                            wb.lock_view = None;
                            let id = wb.tabs[0].id.clone();
                            let tx = tx.clone();
                            std::thread::spawn(move || {
                                let result = (|| -> Result<String, String> {
                                    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
                                    stream.set_read_timeout(Some(Duration::from_secs(8))).map_err(|e| e.to_string())?;
                                    let body = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"agent_wait","arguments":{"terminal":id,"timeout_ms":1000}}}).to_string();
                                    write!(stream, "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).map_err(|e| e.to_string())?;
                                    let mut response = String::new();
                                    stream.read_to_string(&mut response).map_err(|e| e.to_string())?;
                                    Ok(response)
                                })();
                                let _ = tx.send(result);
                            });
                            phase = 10;
                        }
                        10 => if let Ok(response) = rx.try_recv() {
                            let response = response?;
                            if !response.contains("\"isError\":false") || !response.contains("\\\"state\\\":\\\"idle\\\"") {
                                return Err(format!("bad agent_wait HTTP response: {response}"));
                            }
                            session.send_raw(b"private prompt\r".to_vec());
                            window.minimize_window();
                            phase = 2;
                        },
                        2 if !wb.monitor_window_visible
                            && session.agent_status().is_some_and(|s| s.state == "done") =>
                        {
                            window.activate_window();
                            phase = 3;
                        }
                        3 if wb.monitor_window_visible
                            && window.is_window_active()
                            && session.agent_status().is_some_and(|s| s.state == "idle") =>
                        {
                            wb.persist_workspaces();
                            let bytes = std::fs::read(
                                Workbench::settings_path().ok_or("missing path")?,
                            )
                            .map_err(|e| e.to_string())?;
                            let saved: serde_json::Value =
                                serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                            if saved["agent_sound"] != "off" {
                                return Err("sound setting not persisted".into());
                            }
                            session.shutdown();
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
    runtime.shutdown().unwrap();
    result
        .lock()
        .unwrap()
        .take()
        .expect("result")
        .expect("agent GUI lifecycle");
}

#[test]
#[ignore = "requires isolated X11 and a previous persisted agent GUI fixture"]
fn disabled_agent_sound_restores_after_restart() {
    let result = Arc::new(Mutex::new(None));
    let output = result.clone();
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
            app.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let status = handle
                .update(app, |wb, _, cx| {
                    let valid = wb.agent_sound == crate::shell::agent::AgentSound::Off;
                    for tab in &wb.tabs {
                        tab.primary_view.read(cx).session.shutdown();
                    }
                    valid
                })
                .unwrap_or(false);
            *output.lock().unwrap() = Some(status);
            app.update(|app| app.quit());
        })
        .detach();
    });
    assert_eq!(*result.lock().unwrap(), Some(true));
}
