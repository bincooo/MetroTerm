//! Unit tests for the `term-core` crate.

use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use parking_lot::Mutex;
use term_theme::TerminalScheme;
use term_vt::{TerminalGridSize, VtKeyInput};

use crate::domain::*;
use crate::resolve_reported_cwd;
use crate::runtime::*;
use crate::transport::*;
use crate::{proxy, serial, tcp};
/// Poll `condition` for up to eight seconds; returns whether it became true.
fn wait_until(condition: impl Fn() -> bool) -> bool {
    let until = std::time::Instant::now() + Duration::from_secs(8);
    while std::time::Instant::now() < until {
        if condition() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}

/// Read one HTTP request head (through the blank line) byte by byte.
fn read_http_request_head(socket: &mut std::net::TcpStream) -> Vec<u8> {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        socket.read_exact(&mut byte).unwrap();
        request.push(byte[0]);
    }
    request
}

#[test]
fn profile_term_defaults_and_round_trips() {
    let profile = ConnectionProfile::local_default();
    assert_eq!(profile.term_name(), "xterm-256color");
    let mut custom = profile.clone();
    custom.term = Some("  xterm-kitty  ".into());
    assert_eq!(custom.term_name(), "xterm-kitty");
    custom.term = Some(String::new());
    assert_eq!(custom.term_name(), "xterm-256color");

    // Profiles saved before TERM existed still deserialize (term -> None).
    let mut json = serde_json::to_value(&profile).unwrap();
    json.as_object_mut().unwrap().remove("term");
    let old: ConnectionProfile = serde_json::from_value(json).unwrap();
    assert_eq!(old.term, None);
    assert_eq!(old.term_name(), "xterm-256color");
}

#[test]
fn kitty_terminal_types_force_terminal_images() {
    assert!(term_is_kitty_like("xterm-kitty"));
    assert!(term_is_kitty_like("xterm-ghostty"));
    assert!(!term_is_kitty_like("xterm-256color"));
    assert!(!term_is_kitty_like("screen-256color"));
}

#[cfg(unix)]
#[test]
fn term_handle_is_readable_from_another_thread() {
    let session = TerminalSessionHandle::spawn(
        "test-term-handle",
        ConnectionProfile::local_default(),
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(8);
    while !session.is_alive() {
        assert!(
            std::time::Instant::now() < until,
            "local shell session did not start"
        );
        thread::sleep(Duration::from_millis(10));
    }
    // The shared handle is `Send + Sync`: another thread can lock the live
    // `Term` while the session worker keeps feeding it.
    let handle = session.term_handle();
    let display_offset = thread::spawn(move || handle.lock().grid().display_offset())
        .join()
        .expect("reader thread must not panic");
    // A live viewport sits at the bottom unless the user has scrolled.
    assert_eq!(display_offset, 0);
    // The existing snapshot path still works alongside the shared handle.
    let snapshot = session.snapshot();
    assert!(!snapshot.rows.is_empty());
    session.shutdown();
}

#[test]
fn event_receiver_clones_split_the_stream() {
    // `async_channel` is a work queue, not a broadcast bus: every message is
    // delivered to exactly one clone. `events()` therefore has a single
    // consumer; Phase 2 must pump once and fan out downstream.
    let (tx, rx) = async_channel::bounded::<SessionEvent>(8);
    let clone = rx.clone();
    tx.try_send(SessionEvent::FrameUpdated(7)).unwrap();
    let received = u8::from(clone.try_recv().is_ok()) + u8::from(rx.try_recv().is_ok());
    assert_eq!(received, 1, "one event must reach exactly one clone");
    assert!(clone.try_recv().is_err() && rx.try_recv().is_err());
}

#[test]
fn editing_saved_profile_does_not_retarget_an_open_terminal() {
    let mut running = ConnectionProfile::local_default();
    let original = running.clone();
    let mut saved = running.clone();
    saved.transport = TransportKind::Ssh;
    saved.host = "remote.example".into();
    saved.port = 2222;
    saved.shell = None;
    saved.initial_cwd = None;
    saved.name = "renamed".into();
    saved.favorite = true;
    running.sync_display_metadata_from(&saved);
    assert_eq!(running.name, "renamed");
    assert!(running.favorite);
    assert_eq!(running.transport, original.transport);
    assert_eq!(running.host, original.host);
    assert_eq!(running.port, original.port);
    assert_eq!(running.shell, original.shell);
    assert_eq!(running.initial_cwd, original.initial_cwd);
}

#[test]
fn local_file_scope_is_never_inferred_from_remote_transport() {
    assert!(TransportKind::Local.permits_local_filer());
    for transport in [
        TransportKind::Telnet,
        TransportKind::RawTcp,
        TransportKind::Serial,
    ] {
        assert!(
            !transport.permits_local_filer(),
            "{transport:?} must not use local paths"
        );
    }
}

#[test]
fn generation_filter_rejects_old_output_and_old_exit_events() {
    assert!(current_byte_event(WorkerByteEvent::PtyOutput(1, b"stale".to_vec()), 2).is_none());
    assert!(current_byte_event(WorkerByteEvent::PtyEof(1, Some(0)), 2).is_none());
    assert!(current_byte_event(WorkerByteEvent::TcpConnected(1), 2).is_none());
    assert!(current_byte_event(WorkerByteEvent::TcpReadClosed(1), 2).is_none());
    assert!(current_byte_event(WorkerByteEvent::TcpError(1, "old error".into()), 2).is_none());
    assert!(matches!(
        current_byte_event(WorkerByteEvent::PtyOutput(2, b"new".to_vec()), 2),
        Some(WorkerByteEvent::PtyOutput(2, _))
    ));
    assert!(matches!(
        current_byte_event(WorkerByteEvent::PtyEof(2, Some(7)), 2),
        Some(WorkerByteEvent::PtyEof(2, Some(7)))
    ));
}

#[test]
fn retained_export_is_queued_on_worker_and_remains_available_after_disconnect() {
    let session = TerminalSessionHandle::spawn(
        "export-test",
        ConnectionProfile::local_default(),
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        false,
    )
    .unwrap();
    let first = session
        .export_retained_text()
        .recv_blocking()
        .unwrap()
        .unwrap();
    assert!(first.contains("Simulated endpoint"));
    let ansi = session
        .export_retained_ansi()
        .recv_blocking()
        .unwrap()
        .unwrap();
    assert!(ansi.contains("Simulated endpoint"));
    assert!(ansi.ends_with("\x1b[0m"));
    session.disconnect();
    let second = session
        .export_retained_text()
        .recv_blocking()
        .unwrap()
        .unwrap();
    assert!(second.contains("Simulated endpoint"));
    session.shutdown();
    let closed = session.export_retained_text();
    assert!(closed.recv_blocking().is_err());
}

#[test]
fn select_all_capture_matches_viewport_and_rejects_full_queue() {
    let session = TerminalSessionHandle::spawn(
        "all-capture",
        ConnectionProfile::local_default(),
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        false,
    )
    .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while !session.is_alive() {
        assert!(std::time::Instant::now() < until);
        thread::sleep(Duration::from_millis(5));
    }
    session.send_raw(b"capture-marker");
    let (frame, text) = session
        .capture_all_selection()
        .recv_blocking()
        .unwrap()
        .unwrap();
    assert!(text.contains("capture-marker"));
    assert!(
        frame
            .rows
            .iter()
            .any(|row| row.text.contains("capture-marker"))
    );
    let row = frame
        .rows
        .iter()
        .position(|row| row.text.contains("capture-marker"))
        .unwrap() as u16;
    let line = session
        .capture_logical_line(frame.clone(), row)
        .recv_blocking()
        .unwrap()
        .unwrap();
    assert!(line.contains("capture-marker"));
    session.send_raw(b"\x1b[2J\x1b[Hmodified");
    let stale = session
        .capture_logical_line(frame.clone(), row)
        .recv_blocking()
        .unwrap();
    assert!(stale.unwrap_err().contains("changed"));
    let (tx, _rx) = async_channel::bounded(1);
    tx.try_send(SessionCommand::ClearScreen).unwrap();
    let mut blocked = session.clone();
    blocked.cmd_tx = tx;
    let error = blocked
        .capture_all_selection()
        .recv_blocking()
        .unwrap()
        .unwrap_err();
    assert!(error.contains("queue is full"));
    let error = blocked
        .capture_logical_line(frame, row)
        .recv_blocking()
        .unwrap()
        .unwrap_err();
    assert!(error.contains("queue is full"));
    session.shutdown();
}

#[test]
fn full_command_queue_rejects_and_lifecycle_remains_available() {
    let session = TerminalSessionHandle::spawn(
        "queue-test",
        ConnectionProfile::local_default(),
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        false,
    )
    .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while !session.is_alive() {
        assert!(std::time::Instant::now() < until);
        thread::sleep(Duration::from_millis(5));
    }
    // Replace only the producer queue: the real worker cannot drain this full queue.
    // Lifecycle uses a separate shared mailbox observed by the real worker.
    let (tx, _rx) = async_channel::bounded(1);
    tx.try_send(SessionCommand::ClearScreen).unwrap();
    let mut saturated = session.clone();
    saturated.cmd_tx = tx;
    saturated.send_raw(b"not queued");
    assert!(saturated.input_budget.lock().items == 0);
    let result = saturated.export_retained_text().recv_blocking().unwrap();
    assert!(result.unwrap_err().contains("full"));
    saturated.disconnect();
    while session.runtime_state() != SessionRuntimeState::Disconnected {
        assert!(std::time::Instant::now() < until);
        thread::sleep(Duration::from_millis(5));
    }
    saturated.shutdown();
}

#[test]
fn shutdown_cannot_be_overwritten_by_later_reconnect() {
    // Prevent the live worker from racing this mailbox-specific check.
    let session = TerminalSessionHandle::spawn(
        "priority-test",
        ConnectionProfile::local_default(),
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        false,
    )
    .unwrap();
    let lifecycle = Arc::new(Mutex::new(None));
    let mut isolated = session.clone();
    isolated.lifecycle = lifecycle.clone();
    isolated.shutdown();
    isolated.reconnect();
    isolated.disconnect();
    assert!(matches!(*lifecycle.lock(), Some(SessionCommand::Shutdown)));
    session.shutdown();
}

#[test]
fn input_budget_limits_items_and_bytes_and_releases_reservations() {
    let mut budget = InputBudget::default();
    assert!(!budget.reserve(INPUT_MAX_ITEM_BYTES + 1));
    for _ in 0..INPUT_MAX_QUEUED {
        assert!(budget.reserve(0));
    }
    assert!(!budget.reserve(0));
    for _ in 0..INPUT_MAX_QUEUED {
        budget.release(0);
    }
    for _ in 0..(INPUT_MAX_BYTES / INPUT_MAX_ITEM_BYTES) {
        assert!(budget.reserve(INPUT_MAX_ITEM_BYTES));
    }
    assert!(!budget.reserve(1));
    budget.release(INPUT_MAX_ITEM_BYTES);
    assert!(budget.reserve(1));
}

#[test]
fn input_over_limit_is_visible_and_does_not_echo_payload() {
    let session = TerminalSessionHandle::spawn(
        "input-limit",
        ConnectionProfile::local_default(),
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        false,
    )
    .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while !session.is_alive() {
        assert!(std::time::Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    }
    session.send_raw(vec![b'Z'; INPUT_MAX_ITEM_BYTES + 1]);
    loop {
        let snap = session.snapshot();
        if snap
            .rows
            .iter()
            .any(|row| row.text.contains("Input queue full"))
        {
            assert!(!snap.rows.iter().any(|row| row.text.contains("ZZZZZZZZ")));
            break;
        }
        assert!(std::time::Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    }
    session.shutdown();
}

#[test]
fn delayed_input_lease_cannot_cross_a_reconnect() {
    let session = TerminalSessionHandle::spawn(
        "lease",
        ConnectionProfile::local_default(),
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        false,
    )
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while session.input_lease().is_none() {
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    let old = session.input_lease().unwrap();
    session.reconnect();
    assert!(!old.is_current());
    assert!(!old.try_send_raw(b"OLD_LEASE_MARKER".to_vec()));
    assert!(session.input_lease().is_none());
    let new = loop {
        if let Some(lease) = session.input_lease() {
            break lease;
        }
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    };
    assert!(new.try_send_raw(b"NEW_LEASE_MARKER".to_vec()));
    loop {
        let snap = session.snapshot();
        if snap
            .rows
            .iter()
            .any(|row| row.text.contains("NEW_LEASE_MARKER"))
        {
            assert!(
                !snap
                    .rows
                    .iter()
                    .any(|row| row.text.contains("OLD_LEASE_MARKER"))
            );
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    session.shutdown();
}

#[test]
fn recent_capture_is_bounded_and_stale_lease_is_rejected() {
    let session = TerminalSessionHandle::spawn(
        "recent-capture",
        ConnectionProfile::local_default(),
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        false,
    )
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let lease = loop {
        if let Some(lease) = session.input_lease() {
            break lease;
        }
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    };
    let value = lease.capture_recent(200).recv_blocking().unwrap().unwrap();
    assert!(value.text.contains("Simulated endpoint"));
    assert!(value.text.len() <= 48 * 1024);
    assert!(lease.capture_recent(2001).recv_blocking().unwrap().is_err());
    session.reconnect();
    assert!(lease.capture_recent(20).recv_blocking().unwrap().is_err());
    session.shutdown();
}
#[test]
fn authoritative_state_survives_full_event_queue() {
    let status = SessionStatus::new();
    let (tx, rx) = async_channel::bounded(1);
    assert_eq!(status.get(), SessionRuntimeState::Connecting);
    tx.try_send(SessionEvent::Bell).unwrap();
    status.set(SessionRuntimeState::Online, &tx);
    assert_eq!(status.get(), SessionRuntimeState::Online);
    assert!(matches!(rx.try_recv(), Ok(SessionEvent::Bell)));
    status.set(SessionRuntimeState::Disconnected, &tx);
    assert_eq!(status.get(), SessionRuntimeState::Disconnected);
    assert!(matches!(
        rx.try_recv(),
        Ok(SessionEvent::StateChanged(
            SessionRuntimeState::Disconnected
        ))
    ));
}

#[test]
fn failed_local_start_never_reports_online_or_echoes_input() {
    let mut profile = ConnectionProfile::local_default();
    profile.shell = Some("/metroterm-no-such-executable-test".into());
    let session = TerminalSessionHandle::spawn(
        "failed-local",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    assert!(!session.is_alive());
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while session.runtime_state() == SessionRuntimeState::Connecting {
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(session.runtime_state(), SessionRuntimeState::Disconnected);
    assert!(!session.is_alive());
    session.send_raw(b"must_not_echo_7349");
    thread::sleep(Duration::from_millis(60));
    assert!(
        !session
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains("must_not_echo_7349"))
    );
    session.shutdown();
}

#[cfg(unix)]
#[test]
fn old_reader_output_and_eof_cannot_change_reconnected_session() {
    fn wait_for(mut condition: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(
                std::time::Instant::now() < deadline,
                "session test timed out"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
    let mut profile = ConnectionProfile::local_default();
    profile.shell = Some("/bin/sh".into());
    let session = TerminalSessionHandle::spawn(
        "stale-reader",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    wait_for(|| session.is_alive());
    let old_pid = session.child_pid.load(Ordering::Relaxed);
    // The surviving child keeps the old slave PTY open after the shell is killed.
    // The marker is assembled by printf, so the echoed command is not a match.
    let marker_dir = tempfile::tempdir().unwrap();
    let marker = marker_dir.path().join("old-reader-ran");
    let command = format!(
        "stty -echo; (trap '' HUP; sleep 1; : > '{}'; printf 'OLD_%s_END\\n' STALE) & printf 'READY_%s_END\\n' MARK\n",
        marker.display()
    );
    session.send_raw(command.into_bytes());
    wait_for(|| {
        session
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains("READY_MARK_END"))
    });
    session.reconnect();
    wait_for(|| session.is_alive() && session.child_pid.load(Ordering::Relaxed) != old_pid);
    session.send_raw(b"printf 'NEW_%s_END\\n' LIVE\n");
    wait_for(|| {
        session
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains("NEW_LIVE_END"))
    });
    wait_for(|| marker.exists());
    thread::sleep(Duration::from_millis(300));
    assert!(
        session.is_alive(),
        "old EOF must not disconnect the new PTY"
    );
    assert!(
        !session
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains("OLD_STALE_END")),
        "old PTY output must be ignored"
    );
    session.shutdown();
}

#[cfg(unix)]
#[test]
fn stalled_local_pty_input_does_not_block_disconnect_or_reconnect() {
    let mut profile = ConnectionProfile::local_default();
    profile.shell = Some("/bin/sh".into());
    let session = TerminalSessionHandle::spawn(
        "stalled-pty",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let wait = |f: &dyn Fn() -> bool| {
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(std::time::Instant::now() < until, "timed out");
            thread::sleep(Duration::from_millis(10));
        }
    };
    wait(&|| session.is_alive());
    let old_pid = session.child_pid.load(Ordering::Relaxed);
    session.send_raw(b"stty -echo; printf 'BLOCK_READY\\n'; exec sleep 30\n");
    wait(&|| {
        session
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains("BLOCK_READY"))
    });
    for _ in 0..140 {
        session.send_raw(vec![b'X'; 64 * 1024]);
    }
    session.disconnect();
    wait(&|| session.runtime_state() == SessionRuntimeState::Disconnected);
    session.reconnect();
    wait(&|| {
        session.is_alive()
            && session.child_pid.load(Ordering::Relaxed) != 0
            && session.child_pid.load(Ordering::Relaxed) != old_pid
    });
    session.send_raw(b"printf 'RECOVER_%s\\n' OK\n");
    wait(&|| {
        session
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains("RECOVER_OK"))
    });
    session.shutdown();
}

#[test]
fn kitty_key_press_and_release_reach_tcp_transport() {
    use std::net::TcpListener;
    use std::sync::mpsc;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (result_tx, result_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket.write_all(b"\x1b[>11uKITTY_READY").unwrap();
        let mut bytes = [0; 14];
        socket.read_exact(&mut bytes).unwrap();
        result_tx.send(bytes).unwrap();
    });
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::RawTcp;
    profile.host = "127.0.0.1".into();
    profile.port = port;
    let session = TerminalSessionHandle::spawn(
        "kitty-tcp",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while !session
        .snapshot()
        .rows
        .iter()
        .any(|row| row.text.contains("KITTY_READY"))
    {
        assert!(std::time::Instant::now() < until, "kitty mode timed out");
        thread::sleep(Duration::from_millis(10));
    }
    let mut input = VtKeyInput {
        key: "a".into(),
        text: Some("a".into()),
        modifiers: term_vt::VtModifiers::default(),
        action: term_vt::VtKeyAction::Press,
    };
    session.send_key(input.clone());
    input.action = term_vt::VtKeyAction::Release;
    session.send_key(input);
    assert_eq!(
        &result_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        b"\x1b[97u\x1b[97;1:3u"
    );
    session.shutdown();
    server.join().unwrap();
}

#[test]
fn synchronized_output_timeout_flushes_text_and_replies_over_tcp() {
    use std::net::TcpListener;
    use std::sync::mpsc;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (result_tx, result_rx) = mpsc::channel();
    let (continue_tx, continue_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket.write_all(b"\x1b[H\x1b[?2026hHOLD\x1b[6n").unwrap();
        let mut reply = [0; 6];
        socket.read_exact(&mut reply).unwrap();
        result_tx.send(reply).unwrap();
        continue_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    });
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::RawTcp;
    profile.host = "127.0.0.1".into();
    profile.port = port;
    let session = TerminalSessionHandle::spawn(
        "sync-timeout-tcp",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    assert_eq!(
        &result_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        b"\x1b[1;5R"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !session
        .snapshot()
        .rows
        .iter()
        .any(|row| row.text.contains("HOLD"))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "synchronized text was not published"
        );
        thread::sleep(Duration::from_millis(10));
    }
    continue_tx.send(()).unwrap();
    session.shutdown();
    server.join().unwrap();
}

#[test]
fn kitty_image_and_coordinate_deletion_reach_session_snapshots_over_tcp() {
    use std::net::TcpListener;
    use std::sync::mpsc;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (continue_tx, continue_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        // Fragment the APC across transport writes to exercise the streaming path.
        socket
            .write_all(b"\x1b[2;3H\x1b_Ga=T,i=31,f=32,s=1,")
            .unwrap();
        socket
            .write_all(b"v=1,c=2,r=2,C=1,q=2;/wAA/w==\x1b\\")
            .unwrap();
        continue_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        socket
            .write_all(b"\x1b_Ga=d,d=P,x=4,y=3,q=2\x1b\\KITTY_DELETED")
            .unwrap();
        continue_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    });
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::RawTcp;
    profile.host = "127.0.0.1".into();
    profile.port = port;
    let session = TerminalSessionHandle::spawn(
        "kitty-image-tcp",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while session.snapshot().images.len() != 1 {
        assert!(
            std::time::Instant::now() < deadline,
            "image did not reach the snapshot"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let image = session.snapshot().images[0].clone();
    assert_eq!((image.viewport_col, image.viewport_row), (2, 1));
    assert_eq!(&image.pixels.bgra[..4], &[0, 0, 255, 255]);
    continue_tx.send(()).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let frame = session.snapshot();
        if frame.images.is_empty() && frame.rows.iter().any(|r| r.text.contains("KITTY_DELETED")) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "deletion did not reach the snapshot"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        &image.pixels.bgra[..4],
        &[0, 0, 255, 255],
        "old snapshots keep pixels alive"
    );
    continue_tx.send(()).unwrap();
    session.shutdown();
    server.join().unwrap();
}

#[test]
fn focus_reports_use_live_mode_and_reach_tcp_transport() {
    use std::net::TcpListener;
    use std::sync::mpsc;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (result_tx, result_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket.write_all(b"\x1b[?1004hFOCUS_ON").unwrap();
        let mut focus = [0; 6];
        socket.read_exact(&mut focus).unwrap();
        socket.write_all(b"\x1b[?1004lFOCUS_OFF").unwrap();
        let mut marker = [0; 1];
        socket.read_exact(&mut marker).unwrap();
        result_tx.send((focus, marker)).unwrap();
    });
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::RawTcp;
    profile.host = "127.0.0.1".into();
    profile.port = port;
    let session = TerminalSessionHandle::spawn(
        "focus-tcp",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let wait_mode = |enabled: bool| {
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while session.snapshot().modes.focus_events != enabled || !session.is_alive() {
            assert!(std::time::Instant::now() < until, "focus mode timed out");
            thread::sleep(Duration::from_millis(10));
        }
    };
    wait_mode(true);
    session.send_focus(true);
    session.send_focus(false);
    wait_mode(false);
    session.send_focus(true);
    session.send_raw(b"X");
    let (focus, marker) = result_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(&focus, b"\x1b[I\x1b[O");
    assert_eq!(&marker, b"X");
    session.shutdown();
    server.join().unwrap();
}

#[test]
fn tcp_roundtrip_half_close_and_reconnect_are_real_and_isolated() {
    use std::net::{Shutdown, TcpListener};
    use std::sync::mpsc;
    fn wait_for(mut f: impl FnMut() -> bool) {
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(std::time::Instant::now() < until, "session timed out");
            thread::sleep(Duration::from_millis(10));
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (received_tx, received_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut first, _) = listener.accept().unwrap();
        first
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        first.write_all(b"SERVER_FIRST\r\n").unwrap();
        first.shutdown(Shutdown::Write).unwrap();
        let mut bytes = [0; 5];
        first.read_exact(&mut bytes).unwrap();
        received_tx.send(bytes).unwrap();
        let (mut second, _) = listener.accept().unwrap();
        second.write_all(b"SERVER_SECOND\r\n").unwrap();
        thread::sleep(Duration::from_millis(100));
    });
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::RawTcp;
    profile.host = "127.0.0.1".into();
    profile.port = port;
    let session = TerminalSessionHandle::spawn(
        "tcp-test",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let has_text = |needle: &str| {
        session
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains(needle))
    };
    wait_for(|| {
        session.runtime_state() == SessionRuntimeState::ReadClosed
            && has_text("SERVER_FIRST")
            && has_text("local input remains enabled")
    });
    session.send_raw(vec![0x00, 0xff, 0x41, 0x0d, 0x0a]);
    assert_eq!(
        received_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        [0x00, 0xff, 0x41, 0x0d, 0x0a]
    );
    session.reconnect();
    wait_for(|| session.is_alive() && has_text("SERVER_SECOND"));
    session.disconnect();
    wait_for(|| session.runtime_state() == SessionRuntimeState::Disconnected);
    session.shutdown();
    server.join().unwrap();
}

#[cfg(unix)]
#[test]
fn disconnect_reaps_a_child_that_ignores_hup() {
    let mut profile = ConnectionProfile::local_default();
    profile.shell = Some("/bin/sh".into());
    let session = TerminalSessionHandle::spawn(
        "ignore-hup",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    let wait = |condition: &dyn Fn() -> bool| {
        while !condition() {
            assert!(std::time::Instant::now() < until, "timed out");
            thread::sleep(Duration::from_millis(10));
        }
    };
    wait(&|| session.is_alive());
    let pid = session.child_pid.load(Ordering::Relaxed);
    session.send_raw(b"trap '' HUP; printf 'IGNORE_READY\\n'; exec sleep 30\n");
    wait(&|| {
        session
            .snapshot()
            .rows
            .iter()
            .any(|row| row.text.contains("IGNORE_READY"))
    });
    session.disconnect();
    wait(&|| session.runtime_state() == SessionRuntimeState::Disconnected);
    wait(&|| {
        // SAFETY: signal zero checks whether this known child PID exists.
        unsafe {
            libc::kill(pid as i32, 0) == -1
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        }
    });
    session.shutdown();
}

#[test]
fn queued_old_input_is_not_sent_to_reconnected_tcp_session() {
    use std::net::TcpListener;
    use std::sync::mpsc;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (received, rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let (_first, _) = listener.accept().unwrap();
        let (mut second, _) = listener.accept().unwrap();
        second
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = [0; 3];
        second.read_exact(&mut bytes).unwrap();
        received.send(bytes).unwrap();
    });
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::RawTcp;
    profile.host = "127.0.0.1".into();
    profile.port = port;
    let session = TerminalSessionHandle::spawn(
        "tcp-stale-input",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while !session.is_alive() {
        assert!(std::time::Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    }
    session.reconnect();
    // Simulate a producer that captured epoch zero before reconnect but enqueued later.
    session.send_input(SessionCommand::WriteRaw(0, b"OLD".to_vec()));
    while !session.is_alive()
        || session
            .snapshot()
            .rows
            .iter()
            .all(|r| !r.text.contains("reconnecting"))
    {
        assert!(std::time::Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    }
    // Also enqueue old data after the new connection is fully online.
    session.send_input(SessionCommand::WriteRaw(0, b"OLD".to_vec()));
    session.send_raw(b"NEW");
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), *b"NEW");
    session.shutdown();
    server.join().unwrap();
}

#[test]
fn tcp_disconnect_closes_only_its_own_socket() {
    use std::net::TcpListener;
    use std::sync::mpsc;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut first, _) = listener.accept().unwrap();
        let (mut second, _) = listener.accept().unwrap();
        first
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        second
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut byte = [0; 1];
        assert_eq!(first.read(&mut byte).unwrap(), 0);
        tx.send(()).unwrap();
        second.read_exact(&mut byte).unwrap();
        assert_eq!(byte, [b'Z']);
    });
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::RawTcp;
    profile.host = "127.0.0.1".into();
    profile.port = port;
    let first = TerminalSessionHandle::spawn(
        "tcp-first",
        profile.clone(),
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while !first.is_alive() {
        assert!(std::time::Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    }
    let second = TerminalSessionHandle::spawn(
        "tcp-second",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    while !second.is_alive() {
        assert!(std::time::Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    }
    first.disconnect();
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(!first.is_alive());
    assert!(second.is_alive());
    second.send_raw(b"Z");
    server.join().unwrap();
    first.shutdown();
    second.shutdown();
}

#[test]
fn tcp_proxy_password_prompt_is_ephemeral_and_generation_bound() {
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request = read_http_request_head(&mut socket);
        let req = std::str::from_utf8(&request).unwrap();
        assert!(req.starts_with("CONNECT target.invalid:3333 HTTP/1.1\r\n"));
        assert!(req.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
        socket
            .write_all(b"HTTP/1.1 200 OK\r\n\r\nAUTH_PROXY_OK\r\n")
            .unwrap();
        thread::sleep(Duration::from_millis(200));
    });
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::RawTcp;
    profile.host = "target.invalid".into();
    profile.port = 3333;
    profile.proxy = ProxySpec::HttpConnect {
        host: "127.0.0.1".into(),
        port,
    };
    profile.proxy_username = Some("user".into());
    let serialized = serde_json::to_string(&profile).unwrap();
    // The secret value must not appear; the `ssh_remember_password` field name may.
    assert!(!serialized.contains("\"pass\""));
    let session = TerminalSessionHandle::spawn(
        "proxy-auth",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let prompt = loop {
        if let Ok(prompt) = session.ssh_password_prompts().try_recv() {
            break prompt;
        }
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    };
    assert!(
        matches!(&prompt.kind, SessionAuthPromptKind::ProxyPassword { proxy_host, username } if proxy_host == &format!("127.0.0.1:{port}") && username == "user")
    );
    assert!(session.answer_ssh_password(prompt, Some(zeroize::Zeroizing::new("pass".into()))));
    while !session
        .snapshot()
        .rows
        .iter()
        .any(|r| r.text.contains("AUTH_PROXY_OK"))
    {
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    session.shutdown();
    server.join().unwrap();

    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::RawTcp;
    profile.host = "target.invalid".into();
    profile.port = 3333;
    profile.proxy = ProxySpec::HttpConnect {
        host: "127.0.0.1".into(),
        port: 1,
    };
    profile.proxy_username = Some("user".into());
    let session = TerminalSessionHandle::spawn(
        "proxy-cancel",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let prompt = loop {
        if let Ok(prompt) = session.ssh_password_prompts().try_recv() {
            break prompt;
        }
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    };
    session.disconnect();
    assert!(!session.answer_ssh_password(prompt, Some(zeroize::Zeroizing::new("pass".into()))));
    session.shutdown();
}

#[test]
#[ignore = "requires isolated unlocked Secret Service"]
fn stored_global_proxy_authenticates_tcp_and_telnet_without_prompt() {
    for transport in [TransportKind::RawTcp, TransportKind::Telnet] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let spec = ProxySpec::HttpConnect {
            host: "127.0.0.1".into(),
            port,
        };
        let id = proxy::save_global_password(&spec, "user", zeroize::Zeroizing::new("pass".into()))
            .unwrap();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(8)))
                .unwrap();
            let req = read_http_request_head(&mut socket);
            assert!(
                std::str::from_utf8(&req)
                    .unwrap()
                    .contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n")
            );
            socket
                .write_all(b"HTTP/1.1 200 OK\r\n\r\nSTORED_PROXY_OK\r\n")
                .unwrap();
            thread::sleep(Duration::from_secs(1));
        });
        let mut profile = ConnectionProfile::local_default();
        profile.transport = transport;
        profile.host = "target.invalid".into();
        profile.port = 3333;
        profile.proxy = spec.clone();
        profile.proxy_username = Some("user".into());
        profile.use_global_proxy = true;
        profile.global_proxy_credential_id = Some(id.clone());
        let json = serde_json::to_string(&profile).unwrap();
        assert!(!json.contains(&id));
        assert!(!json.contains("\"pass\""));
        let session = TerminalSessionHandle::spawn(
            "stored-proxy",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !session
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains("STORED_PROXY_OK"))
        {
            assert!(
                session.ssh_password_prompts().try_recv().is_err(),
                "stored global credential unexpectedly prompted"
            );
            assert!(
                std::time::Instant::now() < deadline,
                "stored global proxy did not connect"
            );
            thread::sleep(Duration::from_millis(10));
        }
        session.shutdown();
        server.join().unwrap();
        proxy::delete_global_password(&spec, "user", &id).unwrap();
    }
}

#[test]
#[ignore = "requires isolated unlocked Secret Service"]
fn stored_global_socks5_authenticates_session_without_prompt() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let spec = ProxySpec::Socks5 {
        host: "127.0.0.1".into(),
        port: listener.local_addr().unwrap().port(),
    };
    let id =
        proxy::save_global_password(&spec, "user", zeroize::Zeroizing::new("pass".into())).unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut methods = [0; 3];
        socket.read_exact(&mut methods).unwrap();
        assert_eq!(methods, [5, 1, 2]);
        socket.write_all(&[5, 2]).unwrap();
        let mut head = [0; 2];
        socket.read_exact(&mut head).unwrap();
        assert_eq!(head, [1, 4]);
        let mut username = [0; 4];
        socket.read_exact(&mut username).unwrap();
        assert_eq!(&username, b"user");
        let mut len = [0];
        socket.read_exact(&mut len).unwrap();
        assert_eq!(len[0], 4);
        let mut password = [0; 4];
        socket.read_exact(&mut password).unwrap();
        assert_eq!(&password, b"pass");
        socket.write_all(&[1, 0]).unwrap();
        let mut request = [0; 5];
        socket.read_exact(&mut request).unwrap();
        assert_eq!(&request[..4], &[5, 1, 0, 3]);
        let mut name_port = vec![0; request[4] as usize + 2];
        socket.read_exact(&mut name_port).unwrap();
        assert_eq!(&name_port[..request[4] as usize], b"target.invalid");
        socket.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
        socket.write_all(b"SOCKS_STORED_OK\r\n").unwrap();
        thread::sleep(Duration::from_secs(1));
    });
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::RawTcp;
    profile.host = "target.invalid".into();
    profile.port = 3333;
    profile.proxy = spec.clone();
    profile.proxy_username = Some("user".into());
    profile.use_global_proxy = true;
    profile.global_proxy_credential_id = Some(id.clone());
    let session = TerminalSessionHandle::spawn(
        "stored-socks",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !session
        .snapshot()
        .rows
        .iter()
        .any(|r| r.text.contains("SOCKS_STORED_OK"))
    {
        assert!(session.ssh_password_prompts().try_recv().is_err());
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    session.shutdown();
    server.join().unwrap();
    proxy::delete_global_password(&spec, "user", &id).unwrap();
}

#[test]
#[ignore = "requires isolated unlocked Secret Service"]
fn missing_global_proxy_credential_does_not_connect_directly_or_prompt() {
    let target = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    target.set_nonblocking(true).unwrap();
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::RawTcp;
    profile.host = "127.0.0.1".into();
    profile.port = target.local_addr().unwrap().port();
    profile.proxy = ProxySpec::HttpConnect {
        host: "127.0.0.1".into(),
        port: 1,
    };
    profile.proxy_username = Some("user".into());
    profile.use_global_proxy = true;
    profile.global_proxy_credential_id = Some("00000000000000000000000000000000".into());
    let session = TerminalSessionHandle::spawn(
        "missing-global-credential",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while session.runtime_state() != SessionRuntimeState::Disconnected {
        assert!(std::time::Instant::now() < deadline);
        assert!(session.ssh_password_prompts().try_recv().is_err());
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        target.accept().is_err(),
        "missing credential bypassed the proxy"
    );
    session.shutdown();
}

#[test]
fn unresolved_global_proxy_never_connects_directly() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::RawTcp;
    profile.host = "127.0.0.1".into();
    profile.port = listener.local_addr().unwrap().port();
    profile.use_global_proxy = true;
    profile.proxy = ProxySpec::None;
    let session = TerminalSessionHandle::spawn(
        "global-unset",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while session.runtime_state() == SessionRuntimeState::Connecting {
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(session.runtime_state(), SessionRuntimeState::Disconnected);
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    session.shutdown();
}

#[test]
fn tcp_session_uses_http_proxy_and_remote_dns() {
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let request = read_http_request_head(&mut socket);
        assert!(request.starts_with(b"CONNECT unresolvable.invalid:3333 HTTP/1.1\r\n"));
        socket
            .write_all(b"HTTP/1.1 200 OK\r\n\r\nPROXY_READY\r\n")
            .unwrap();
        let mut input = [0; 4];
        socket.read_exact(&mut input).unwrap();
        assert_eq!(&input, b"PING");
        socket.write_all(b"PROXY_REPLY\r\n").unwrap();
        thread::sleep(Duration::from_millis(100));
    });
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::RawTcp;
    profile.host = "unresolvable.invalid".into();
    profile.port = 3333;
    profile.proxy = ProxySpec::HttpConnect {
        host: "127.0.0.1".into(),
        port,
    };
    let session = TerminalSessionHandle::spawn(
        "proxy-test",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let has = |needle: &str| {
        session
            .snapshot()
            .rows
            .iter()
            .any(|row| row.text.contains(needle))
    };
    while !session.is_alive() || !has("PROXY_READY") {
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    session.send_raw(b"PING");
    while !has("PROXY_REPLY") {
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    session.shutdown();
    server.join().unwrap();
}

#[test]
fn tcp_failure_and_proxy_never_report_online_or_connect_directly() {
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::RawTcp;
    profile.host = "127.0.0.1".into();
    profile.port = port;
    profile.proxy = ProxySpec::Socks5 {
        host: "127.0.0.1".into(),
        port: 1,
    };
    let session = TerminalSessionHandle::spawn(
        "tcp-proxy",
        profile.clone(),
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while session.runtime_state() == SessionRuntimeState::Connecting {
        assert!(std::time::Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(session.runtime_state(), SessionRuntimeState::Disconnected);
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    session.reconnect();
    thread::sleep(Duration::from_millis(100));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    session.shutdown();
    drop(listener);
    profile.proxy = ProxySpec::None;
    let failed = TerminalSessionHandle::spawn(
        "tcp-refused",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while failed.runtime_state() == SessionRuntimeState::Connecting {
        assert!(std::time::Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(failed.runtime_state(), SessionRuntimeState::Disconnected);
    while !failed
        .snapshot()
        .rows
        .iter()
        .any(|r| r.text.contains("TCP connection error"))
    {
        assert!(std::time::Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    }
    failed.shutdown();
}

#[test]
fn tcp_local_echo_is_opt_in_and_old_profiles_default_to_off() {
    use std::net::TcpListener;
    let original = ConnectionProfile::local_default();
    let mut value = serde_json::to_value(&original).unwrap();
    value.as_object_mut().unwrap().remove("local_echo");
    value.as_object_mut().unwrap().remove("sftp_enabled");
    value.as_object_mut().unwrap().remove("ssh_auth");
    value.as_object_mut().unwrap().remove("ssh_jumps");
    value.as_object_mut().unwrap().remove("ssh_identity_file");
    value
        .as_object_mut()
        .unwrap()
        .remove("ssh_remember_password");
    value.as_object_mut().unwrap().remove("proxy_username");
    value
        .as_object_mut()
        .unwrap()
        .remove("proxy_remember_password");
    value.as_object_mut().unwrap().remove("proxy_credential_id");
    value.as_object_mut().unwrap().remove("use_global_proxy");
    value.as_object_mut().unwrap().remove("serial");
    let legacy: ConnectionProfile = serde_json::from_value(value).unwrap();
    assert!(!legacy.local_echo);
    assert!(legacy.sftp_enabled, "old profiles keep SFTP enabled");
    assert_eq!(legacy.ssh_auth, SshAuthPreference::Auto);
    assert!(legacy.ssh_jumps.is_empty());
    assert!(legacy.ssh_identity_file.is_none());
    assert!(!legacy.ssh_remember_password);
    assert!(legacy.proxy_username.is_none());
    assert!(!legacy.proxy_remember_password);
    assert!(legacy.proxy_credential_id.is_none());
    assert!(!legacy.use_global_proxy);
    assert_eq!(legacy.serial, serial::SerialSettings::default());
    for preference in [
        SshAuthPreference::Auto,
        SshAuthPreference::Agent,
        SshAuthPreference::Password,
        SshAuthPreference::PrivateKey,
        SshAuthPreference::KeyboardInteractive,
    ] {
        let mut p = legacy.clone();
        p.ssh_auth = preference;
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(
            serde_json::from_str::<ConnectionProfile>(&json)
                .unwrap()
                .ssh_auth,
            preference
        );
    }
    for echo in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut profile = original.clone();
        profile.transport = TransportKind::RawTcp;
        profile.host = "127.0.0.1".into();
        profile.port = listener.local_addr().unwrap().port();
        profile.local_echo = echo;
        let server = thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut bytes = [0; 12];
            peer.read_exact(&mut bytes).unwrap();
            assert_eq!(&bytes, b"LOCAL_MARKER");
            thread::sleep(Duration::from_millis(300));
        });
        let session = TerminalSessionHandle::spawn(
            "tcp-echo",
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !session.is_alive() {
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        session.send_raw(b"LOCAL_MARKER");
        thread::sleep(Duration::from_millis(100));
        assert_eq!(
            session
                .snapshot()
                .rows
                .iter()
                .any(|row| row.text.contains("LOCAL_MARKER")),
            echo
        );
        session.shutdown();
        server.join().unwrap();
    }
}

#[test]
fn tcp_write_limit_is_reported_without_sending_partial_input() {
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let mut data = [0; 16];
        assert!(peer.read(&mut data).is_err());
    });
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::RawTcp;
    profile.host = "127.0.0.1".into();
    profile.port = port;
    let session = TerminalSessionHandle::spawn(
        "tcp-limit",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while !session.is_alive() {
        assert!(std::time::Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    }
    session.send_raw(vec![b'a'; tcp::MAX_WRITE_BYTES + 1]);
    while !session
        .snapshot()
        .rows
        .iter()
        .any(|r| r.text.contains("64 KiB"))
    {
        assert!(std::time::Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    }
    server.join().unwrap();
    session.shutdown();
}

#[test]
fn reconnect_preserves_history_replaces_pty_and_leaves_other_session_running() {
    fn wait_for(mut condition: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for session"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
    let mut profile = ConnectionProfile::local_default();
    profile.shell = Some("/bin/sh".to_owned());
    let start = |id| {
        TerminalSessionHandle::spawn(
            id,
            profile.clone(),
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap()
    };
    let first = start("reconnect-first");
    let second = start("reconnect-second");
    wait_for(|| {
        first.child_pid.load(Ordering::Relaxed) != 0
            && second.child_pid.load(Ordering::Relaxed) != 0
    });
    let first_pid = first.child_pid.load(Ordering::Relaxed);
    let second_pid = second.child_pid.load(Ordering::Relaxed);
    first.send_raw(b"printf 'old_%s_marker\\n' OK\n");
    wait_for(|| {
        first
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains("old_OK_marker"))
    });
    first.reconnect();
    wait_for(|| {
        first.child_pid.load(Ordering::Relaxed) != 0
            && first.child_pid.load(Ordering::Relaxed) != first_pid
    });
    first.send_raw(b"printf 'new_%s_marker\\n' OK\n");
    wait_for(|| {
        first
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains("new_OK_marker"))
    });
    let snap = first.snapshot();
    assert!(snap.rows.iter().any(|r| r.text.contains("old_OK_marker")));
    assert!(snap.rows.iter().any(|r| r.text.contains("reconnecting")));
    assert_eq!(second.child_pid.load(Ordering::Relaxed), second_pid);
    second.send_raw(b"printf 'other_%s_marker\\n' OK\n");
    wait_for(|| {
        second
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains("other_OK_marker"))
    });
    first.disconnect();
    wait_for(|| !first.is_alive());
    first.reconnect();
    wait_for(|| first.is_alive() && first.child_pid.load(Ordering::Relaxed) != 0);
    first.send_raw(b"exit\n");
    wait_for(|| !first.is_alive());
    first.reconnect();
    wait_for(|| first.is_alive() && first.child_pid.load(Ordering::Relaxed) != 0);
    first.shutdown();
    second.shutdown();
}

#[test]
fn search_mailbox_coalesces_and_close_survives_a_full_command_queue() {
    let session = TerminalSessionHandle::spawn(
        "search-mailbox",
        ConnectionProfile::local_default(),
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        false,
    )
    .unwrap();
    let mut isolated = session.clone();
    let (tx, _rx) = async_channel::bounded(1);
    tx.try_send(SessionCommand::ClearScreen).unwrap();
    isolated.cmd_tx = tx;
    isolated.pending_search = Arc::new(Mutex::new(None));
    for _ in 0..2000 {
        isolated.set_search("needle".into());
    }
    isolated.set_search(String::new());
    assert_eq!(isolated.pending_search.lock().as_deref(), Some(""));
    isolated.set_search("x".repeat(1025));
    assert_eq!(isolated.pending_search.lock().as_deref(), Some(""));
    session.shutdown();
}

#[cfg(unix)]
#[test]
fn pty_incremental_search_tracks_retained_output_and_navigation() {
    let mut profile = ConnectionProfile::local_default();
    profile.shell = Some("/bin/sh".to_owned());
    let handle = TerminalSessionHandle::spawn(
        "test-pty-search",
        profile,
        TerminalGridSize {
            cols: 40,
            rows: 5,
            cell_width_px: 8,
            cell_height_px: 18,
        },
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    fn wait(handle: &TerminalSessionHandle, stage: &str, mut predicate: impl FnMut() -> bool) {
        let end = std::time::Instant::now() + Duration::from_secs(8);
        while !predicate() {
            assert!(
                std::time::Instant::now() < end,
                "timed out at {stage}: search={:?} rows={:?}",
                handle.snapshot().search,
                handle
                    .snapshot()
                    .rows
                    .iter()
                    .map(|row| row.text.as_ref().to_owned())
                    .collect::<Vec<_>>()
            );
            thread::sleep(Duration::from_millis(15));
        }
    }
    handle.send_raw(br"for i in $(seq 1 18); do printf '\156\145\145\144\154\145\n'; done; printf 'SEARCH_END\n'
".to_vec());
    wait(&handle, "marker", || {
        handle
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains("SEARCH_END"))
    });
    handle.set_search("needle".into());
    wait(&handle, "matches", || {
        let s = handle.snapshot();
        s.search.query.as_ref() == "needle" && !s.search.pending && s.search.total == 18
    });
    let snap = handle.snapshot();
    assert!(snap.search.selected.is_some());
    let initial = snap.search.selected;
    handle.navigate_search(true);
    wait(&handle, "navigation", || {
        handle.snapshot().search.selected != initial
    });
    handle.set_search("xyz_does_not_exist".into());
    wait(&handle, "no matches", || {
        let s = handle.snapshot();
        s.search.query.as_ref() == "xyz_does_not_exist" && !s.search.pending
    });
    assert_eq!(handle.snapshot().search.total, 0);
    handle.set_search(String::new());
    wait(&handle, "close", || {
        handle.snapshot().search.query.is_empty()
    });
    handle.shutdown();
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "requires Python 3 and a real local PTY"]
fn kitty_query_reply_reaches_real_pty_client() {
    let mut profile = ConnectionProfile::local_default();
    profile.shell = Some("/bin/sh".to_owned());
    let handle = TerminalSessionHandle::spawn(
        "kitty-query",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let script = r#"python3 - <<'PY'
import os,select,termios,tty,time
fd=os.open('/dev/tty',os.O_RDWR)
old=termios.tcgetattr(fd)
try:
 tty.setraw(fd)
 os.write(fd,b'\x1b_Ga=q,i=123,f=24,s=1,v=1;AAAA\x1b\\')
 data=b''
 end=time.monotonic()+3
 while time.monotonic()<end and b'\x1b\\' not in data:
  if select.select([fd],[],[],0.1)[0]: data+=os.read(fd,256)
finally:
 termios.tcsetattr(fd,termios.TCSADRAIN,old)
 os.close(fd)
print(('KITTY'+'_QUERY'+'_OK') if b'i=123;OK' in data else ('KITTY'+'_QUERY'+'_FAILED'))
PY
"#;
    handle.send_raw(script.as_bytes());
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    let mut success = false;
    while std::time::Instant::now() < deadline {
        let snap = handle.snapshot();
        if snap.rows.iter().any(|r| r.text.contains("KITTY_QUERY_OK")) {
            success = true;
            break;
        }
        if snap
            .rows
            .iter()
            .any(|r| r.text.contains("KITTY_QUERY_FAILED"))
        {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let snap = handle.snapshot();
    handle.shutdown();
    assert!(
        success,
        "client did not receive query response: {:?}",
        snap.rows
            .iter()
            .map(|r| r.text.as_ref())
            .collect::<Vec<_>>()
    );
}

#[test]
fn real_pty_session_roundtrips_through_libalacritty_terminal() {
    let mut profile = ConnectionProfile::local_default();
    profile.shell = Some("/bin/sh".to_owned());
    let handle = TerminalSessionHandle::spawn(
        "test-pty-1",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .expect("spawn pty session");

    handle.send_raw(b"printf 'ALACRITTY_PTY_OK\\n'\n");
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let mut matched = false;
    while std::time::Instant::now() < deadline {
        let snap = handle.snapshot();
        if snap
            .rows
            .iter()
            .any(|r| r.text.contains("ALACRITTY_PTY_OK"))
        {
            matched = true;
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    handle.shutdown();
    assert!(
        matched,
        "expected real PTY output parsed by alacritty_terminal"
    );
}
#[cfg(target_os = "linux")]
#[test]
fn agent_foreground_termination_and_reconnect_are_generation_safe() {
    let mut profile = ConnectionProfile::local_default();
    profile.shell = Some("/bin/bash".to_owned());
    let session = TerminalSessionHandle::spawn(
        "agent-pty",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    assert!(wait_until(|| session.is_alive()));
    // The foreground process identifies as codex, but this is a harmless sleep fixture.
    session.send_raw(b"bash -c 'exec -a codex sleep 20'\r");
    assert!(
        wait_until(|| session.agent_status().is_some_and(|s| s.id == "codex")),
        "agent foreground was not detected"
    );
    session.send_raw(vec![3]);
    assert!(
        wait_until(|| session.agent_status().is_none()),
        "agent status survived foreground termination"
    );
    session.send_raw(b"bash -c 'exec -a codex sleep 20'\r");
    assert!(wait_until(|| session
        .agent_status()
        .is_some_and(|s| s.id == "codex")));
    session.disconnect();
    assert!(wait_until(|| !session.is_alive()));
    assert!(session.agent_status().is_none());
    session.reconnect();
    assert!(wait_until(|| session.is_alive()));
    assert!(
        session.agent_status().is_none(),
        "old agent leaked into reconnected generation"
    );
    session.shutdown();
}
#[cfg(target_os = "linux")]
#[test]
fn agent_alert_requires_input_and_follows_real_pty_transitions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("codex");
    std::fs::write(&fake, "#!/bin/sh\nprintf '\\033]0;Codex\\007'\nread -r input\nprintf '\\033]0;⠋ Codex\\007'\nsleep 1\nprintf '\\033]0;Codex\\007'\nsleep 5\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut profile = ConnectionProfile::local_default();
    profile.shell = Some("/bin/bash".into());
    let session = TerminalSessionHandle::spawn(
        "agent-turn",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    assert!(wait_until(|| session.is_alive()));
    session.send_raw(format!("{}\r", fake.display()).into_bytes());
    assert!(wait_until(|| session
        .agent_status()
        .is_some_and(|s| s.id == "codex" && s.state == "idle")));
    assert!(!session.take_agent_alert(), "startup must be silent");
    session.send_raw(b"a private prompt\r".to_vec());
    assert!(wait_until(|| session
        .agent_status()
        .is_some_and(|s| s.state == "working")));
    assert!(wait_until(|| session
        .agent_status()
        .is_some_and(|s| s.state == "done")));
    assert!(
        session.take_agent_alert(),
        "submitted completed turn should alert"
    );
    assert!(
        !session.take_agent_alert(),
        "turn should alert at most once"
    );
    session.shutdown();
}
#[cfg(target_os = "linux")]
#[test]
fn agent_waiting_alert_is_once_per_transition_in_real_pty() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("claude");
    let script = r#"#!/bin/sh
printf '\033]0;✳ Claude Code\007'
read -r input
ask() {
  printf '\033[H\033[2J\033]0;Claude Code\007'
  printf 'Bash command\r\n  rm -rf build\r\n Do you want to proceed?\r\n ❯ 1. Yes\r\n  2. Yes, and don\047t ask again\r\n  3. No\r\n Esc to cancel · Tab to amend · ctrl+e to explain\r\n'
}
ask
read -r input
ask
read -r input
printf '\033[H\033[2J\033]0;⠋ Claude Code\007'
read -r input
ask
read -r input
"#;
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut profile = ConnectionProfile::local_default();
    profile.shell = Some("/bin/bash".into());
    let session = TerminalSessionHandle::spawn(
        "agent-wait",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    assert!(wait_until(|| session.is_alive()));
    session.send_raw(format!("{}\r", fake.display()).into_bytes());
    assert!(wait_until(|| session
        .agent_status()
        .is_some_and(|s| s.id == "claude" && s.state == "idle")));
    assert!(!session.take_agent_alert());
    session.send_raw(b"request\r".to_vec());
    assert!(wait_until(|| session
        .agent_status()
        .is_some_and(|s| s.state == "blocked")));
    assert!(
        wait_until(|| session.take_agent_alert()),
        "blocked must enqueue alert"
    );
    thread::sleep(Duration::from_millis(800));
    assert!(
        !session.take_agent_alert(),
        "persistent blocked state repeats no alert"
    );
    session.send_raw(b"\r".to_vec());
    thread::sleep(Duration::from_millis(800));
    assert!(
        !session.take_agent_alert(),
        "same blocked screen redrawn stays silent"
    );
    session.send_raw(b"\r".to_vec());
    assert!(wait_until(|| session
        .agent_status()
        .is_some_and(|s| s.state == "working")));
    session.send_raw(b"\r".to_vec());
    assert!(wait_until(|| session
        .agent_status()
        .is_some_and(|s| s.state == "blocked")));
    assert!(
        wait_until(|| session.take_agent_alert()),
        "a new wait enqueues another alert"
    );
    assert!(!session.take_agent_alert());
    session.disconnect();
    assert!(wait_until(|| !session.is_alive()));
    assert!(
        !session.take_agent_alert(),
        "no stale alert after disconnect"
    );
    session.shutdown();
}

#[cfg(test)]
mod reported_cwd_tests {
    use super::resolve_reported_cwd;

    #[test]
    fn remote_paths_are_accepted_without_a_local_directory_check() {
        // Certainly not a local directory; a remote path must still be usable.
        let remote = "/definitely/not/a/local/dir/metroterm-osc7";
        assert!(!std::path::Path::new(remote).is_dir());
        assert_eq!(
            resolve_reported_cwd(remote, true).as_deref(),
            Some(std::path::Path::new(remote))
        );
        // The same value is rejected for a local session.
        assert!(resolve_reported_cwd(remote, false).is_none());
    }

    #[test]
    fn file_urls_are_unwrapped_and_empty_or_control_values_rejected() {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        if let Some(home) = home.filter(|dir| dir.is_dir()) {
            let url = format!("file://{}/", home.display());
            assert_eq!(
                resolve_reported_cwd(&url, false).as_deref(),
                Some(home.as_path())
            );
            assert_eq!(
                resolve_reported_cwd(&format!("file://localhost{}", home.display()), true)
                    .as_deref(),
                Some(home.as_path())
            );
        }
        assert!(resolve_reported_cwd("", true).is_none());
        assert!(resolve_reported_cwd("file://", true).is_none());
        assert!(resolve_reported_cwd("/tmp/a\u{1}", true).is_none());
    }
}
