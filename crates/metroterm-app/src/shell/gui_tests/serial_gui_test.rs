//! Isolated X11 test of serial profile submission and a live virtual PTY.
use super::*;
use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::sync::{Arc, Mutex};

#[test]
#[ignore = "requires isolated X11 and Unix PTYs"]
fn serial_profile_creates_live_session_and_exchanges_bytes() {
    let mut master = -1;
    let mut slave = -1;
    // SAFETY: valid descriptor pointers and null optional configuration arguments.
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
            )
        },
        0
    );
    let mut name = [0i8; 512];
    // SAFETY: valid slave descriptor and writable buffer.
    assert_eq!(
        unsafe { libc::ttyname_r(slave, name.as_mut_ptr(), name.len()) },
        0
    );
    // SAFETY: ttyname_r succeeded and returned a NUL-terminated name.
    let device = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) }
        .to_str()
        .unwrap()
        .to_owned();
    // SAFETY: valid descriptors owned by the test.
    unsafe {
        libc::close(slave);
        libc::fcntl(master, libc::F_SETFL, libc::O_NONBLOCK);
    }
    // SAFETY: this File takes exclusive ownership of the master descriptor.
    let mut peer = unsafe { std::fs::File::from_raw_fd(master) };
    let server = std::thread::spawn(move || -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut data = Vec::new();
        while data.len() < 6 {
            let mut buf = [0; 16];
            match peer.read(&mut buf) {
                Ok(n) => data.extend_from_slice(&buf[..n]),
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.raw_os_error() == Some(libc::EIO) => {}
                Err(e) => return Err(e.to_string()),
            }
            if Instant::now() >= deadline {
                return Err("serial fixture timed out".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if data != b"GUI_GO" {
            return Err(format!("unexpected input {data:?}"));
        }
        peer.write_all(b"SERIAL_REPLY\r\n")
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
            let mut outcome = Err("timed out waiting for serial GUI session".to_owned());
            for _ in 0..150 {
                app.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let step = handle.update(app, |wb, _, cx| -> Result<bool, String> {
                    match phase {
                        0 => {
                            wb.draft_session_name = "Serial fixture".into();
                            wb.draft_session_host = device.clone();
                            wb.draft_transport = TransportKind::Serial;
                            wb.draft_serial.baud_rate = 19_200;
                            wb.draft_local_echo = true;
                            wb.submit_new_session_draft(cx);
                            let profile = wb
                                .explorer
                                .profiles
                                .iter()
                                .find(|p| p.name == "Serial fixture")
                                .ok_or("profile not saved")?;
                            if profile.transport != TransportKind::Serial
                                || !profile.local_echo
                                || profile.serial.baud_rate != 19_200
                            {
                                return Err("serial profile fields lost".into());
                            }
                            let json = serde_json::to_string(profile).map_err(|e| e.to_string())?;
                            let restored: ConnectionProfile =
                                serde_json::from_str(&json).map_err(|e| e.to_string())?;
                            if restored.serial != profile.serial {
                                return Err("serial settings do not roundtrip".into());
                            }
                            session = wb
                                .tabs
                                .last()
                                .map(|tab| tab.primary_view.read(cx).session.clone());
                            phase = 1;
                        }
                        1 if session
                            .as_ref()
                            .is_some_and(TerminalSessionHandle::is_alive) =>
                        {
                            session.as_ref().unwrap().send_raw(b"GUI_GO");
                            phase = 2;
                        }
                        2 if session.as_ref().is_some_and(|s| {
                            s.snapshot()
                                .rows
                                .iter()
                                .any(|r| r.text.contains("SERIAL_REPLY"))
                        }) =>
                        {
                            if !session
                                .as_ref()
                                .unwrap()
                                .snapshot()
                                .rows
                                .iter()
                                .any(|r| r.text.contains("GUI_GO"))
                            {
                                return Err("serial local echo missing".into());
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
                        outcome = Err(format!("window update failed: {e}"));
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
        .expect("serial GUI test failed");
    server.join().unwrap().expect("serial fixture failed");
}
