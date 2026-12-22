//! Isolated X11 test for creating a Telnet profile and using its live session.
use super::*;
use std::io::{Read, Write};

#[test]
#[ignore = "requires isolated X11"]
fn telnet_profile_creates_live_session_and_exchanges_bytes() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || -> Result<(), String> {
        let (mut socket, _) = listener.accept().map_err(|e| e.to_string())?;
        socket
            .set_read_timeout(Some(Duration::from_secs(15)))
            .map_err(|e| e.to_string())?;
        socket
            .write_all(b"TELNET_READY\r\n")
            .map_err(|e| e.to_string())?;
        let mut bytes = [0; 8];
        socket.read_exact(&mut bytes).map_err(|e| e.to_string())?;
        if &bytes != b"GUI_GO\r\0" {
            return Err(format!("unexpected input {bytes:?}"));
        }
        socket
            .write_all(b"TELNET_REPLY\r\n")
            .map_err(|e| e.to_string())?;
        std::thread::sleep(Duration::from_millis(500));
        Ok(())
    });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(30.0), px(30.0)),
            size(px(1100.0), px(720.0)),
        ))),
        show: true,
        ..Default::default()
    };
    run_gui_phases(
        150,
        Duration::from_millis(100),
        |app| {
            crate::actions::register_keybindings(app);
        },
        options,
        |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
        (),
        "timed out waiting for Telnet GUI session".to_owned(),
        None,
        move |_, app, handle| {
            let mut phase = 0;
            let mut session: Option<TerminalSessionHandle> = None;

            let step = update_workbench(handle, app, |wb, _, cx| -> Result<bool, String> {
                match phase {
                    0 => {
                        wb.draft_state.draft_session_name = "Telnet fixture".into();
                        wb.draft_state.draft_session_host = "127.0.0.1".into();
                        wb.draft_state.draft_session_port = port;
                        wb.draft_state.draft_transport = TransportKind::Telnet;
                        wb.draft_state.draft_local_echo = true;
                        wb.submit_new_session_draft(cx);
                        let profile = wb
                            .explorer_tree(cx)
                            .profiles
                            .iter()
                            .find(|p| p.name == "Telnet fixture")
                            .ok_or("profile not saved")?;
                        if profile.transport != TransportKind::Telnet
                            || !profile.local_echo
                            || profile.port != port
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
                                .any(|r| r.text.contains("TELNET_READY"))
                    }) =>
                    {
                        session.as_ref().unwrap().send_raw(b"GUI_GO\r");
                        phase = 2;
                    }
                    2 if session.as_ref().is_some_and(|s| {
                        s.snapshot()
                            .rows
                            .iter()
                            .any(|r| r.text.contains("TELNET_REPLY"))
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
            step.map_err(|e| format!("window update failed: {e}"))
        },
        None,
    )
    .expect("Telnet GUI test failed");
    server.join().unwrap().expect("Telnet fixture failed");
}
