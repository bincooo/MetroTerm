//! Session transport: local PTY / TCP / serial / SSH open, reader threads, and the worker loop.

use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::Result;
use async_channel::{Receiver, Sender};
use parking_lot::{Mutex, RwLock};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use term_vt::{ScrollCommand, TerminalEmulator, TerminalGridSize, TerminalSnapshot};

use crate::domain::*;
use crate::runtime::*;
use crate::{proxy, pty_io, serial, shell_integration, ssh_jump, ssh_transport, tcp};
pub(crate) type LivePty = (
    Box<dyn MasterPty + Send>,
    pty_io::PtyWriter,
    Arc<AtomicBool>,
);

pub(crate) fn start_local_reader(
    profile: &ConnectionProfile,
    size: TerminalGridSize,
    generation: u64,
    tx: Sender<WorkerByteEvent>,
    child_pid: &AtomicU32,
) -> Result<LivePty> {
    let (master, writer, mut reader, mut child, integration_dir) = open_local_pty(profile, size)?;
    child_pid.store(child.process_id().unwrap_or(0), Ordering::Relaxed);
    let stop = Arc::new(AtomicBool::new(false));
    let reader_stop = stop.clone();
    let writer = pty_io::PtyWriter::start(writer, stop.clone(), generation, tx.clone());
    thread::spawn(move || {
        // Held for the whole thread: the generated startup files must survive
        // until the shell has read them. Dropped at the end, after the child is
        // reaped, so cleanup never races startup.
        let _integration_dir = integration_dir;
        let stop = reader_stop;
        #[cfg(windows)]
        let _io_cancellation = match pty_io::IoCancellation::start(stop.clone()) {
            Ok(guard) => Some(guard),
            Err(error) => {
                pty_io::emit(
                    &tx,
                    &stop,
                    WorkerByteEvent::PtyError(generation, error.to_string()),
                );
                stop.store(true, Ordering::Release);
                None
            }
        };
        let mut buf = [0u8; 16_384];
        while !stop.load(Ordering::Acquire) {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if !pty_io::emit(
                        &tx,
                        &stop,
                        WorkerByteEvent::PtyOutput(generation, buf[..n].to_vec()),
                    ) {
                        break;
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(4))
                }
                #[cfg(unix)]
                Err(err) if err.raw_os_error() == Some(libc::EIO) => break,
                Err(err) => {
                    pty_io::emit(
                        &tx,
                        &stop,
                        WorkerByteEvent::PtyError(generation, err.to_string()),
                    );
                    break;
                }
            }
        }
        // Only this thread owns and reaps the child. Never signal a PID after
        // another thread has reaped it (and the OS may have reused it).
        let mut killed = false;
        let code = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status.exit_code()),
                Err(_) => break None,
                Ok(None) => {}
            }
            if stop.load(Ordering::Acquire) && !killed {
                let _ = child.kill();
                killed = true;
            }
            thread::sleep(Duration::from_millis(4));
        };
        pty_io::emit(&tx, &stop, WorkerByteEvent::PtyEof(generation, code));
    });
    Ok((master, writer, stop))
}

/// Runtime-owned protocol instance. Dropping a connection cancels only that
/// connection. The PTY reader alone owns and reaps its child process.
pub(crate) enum ConnectionTransport {
    Local {
        master: Option<Box<dyn MasterPty + Send>>,
        writer: pty_io::PtyWriter,
        stop: Arc<AtomicBool>,
    },
    Tcp(tcp::TcpTransport),
    Serial(serial::SerialTransport),
    Ssh(ssh_transport::SshTransport),
}

impl ConnectionTransport {
    pub(crate) fn send(&self, bytes: &[u8]) -> std::result::Result<(), &'static str> {
        match self {
            Self::Local { writer, .. } => writer.send(bytes),
            Self::Tcp(tcp) => tcp.send(bytes),
            Self::Serial(serial) => serial.send(bytes),
            Self::Ssh(ssh) => ssh.send(bytes),
        }
    }
    pub(crate) fn resize(&self, size: TerminalGridSize) -> Result<()> {
        match self {
            Self::Ssh(ssh) => ssh.resize(size),
            Self::Tcp(tcp) => tcp.resize(size),
            Self::Local { master, .. } => {
                master.as_ref().expect("live PTY master").resize(PtySize {
                    rows: size.rows,
                    cols: size.cols,
                    pixel_width: size.cols.saturating_mul(size.cell_width_px),
                    pixel_height: size.rows.saturating_mul(size.cell_height_px),
                })?;
                Ok(())
            }
            Self::Serial(_) => Ok(()),
        }
    }
    pub(crate) fn local_echo(&self, profile: &ConnectionProfile) -> bool {
        matches!(self, Self::Tcp(tcp) if tcp.local_echo(profile.local_echo))
            || (matches!(self, Self::Serial(_)) && profile.local_echo)
    }
}
impl Drop for ConnectionTransport {
    fn drop(&mut self) {
        if let Self::Local { stop, master, .. } = self {
            stop.store(true, Ordering::Release);
            // Closing a pseudoconsole can block while Windows drains pipes. Never
            // make the lifecycle worker wait for that platform cleanup.
            #[cfg(windows)]
            if let Some(master) = master.take() {
                thread::spawn(move || drop(master));
            }
            #[cfg(not(windows))]
            let _ = master;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn open_transport(
    profile: &ConnectionProfile,
    size: TerminalGridSize,
    generation: u64,
    events: Sender<WorkerByteEvent>,
    child_pid: &AtomicU32,
    ssh_prompts: Sender<SessionHostKeyPrompt>,
    ssh_password_prompts: Sender<SessionPasswordPrompt>,
    epoch: u64,
    owner: Arc<AtomicU64>,
    initial_password: Option<zeroize::Zeroizing<String>>,
    jump_passwords: Vec<SshJumpPassword>,
) -> Result<ConnectionTransport> {
    if profile.proxy == ProxySpec::None
        && matches!(
            profile.transport,
            TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp
        )
    {
        if profile.proxy_username.is_some() {
            anyhow::bail!(
                "Proxy authentication requires a configured proxy; no connection was made."
            );
        }
        if profile.use_global_proxy {
            anyhow::bail!("Global proxy is not configured; no connection was made.");
        }
    }
    if profile.transport == TransportKind::Ssh && !profile.ssh_jumps.is_empty() {
        ssh_jump::validate(&profile.ssh_jumps, &profile.host, profile.port)?;
    }
    let proxy_auth = profile
        .proxy_username
        .as_ref()
        .map(|username| proxy::PromptContext {
            username: username.clone(),
            global_credential_id: profile
                .use_global_proxy
                .then(|| profile.global_proxy_credential_id.clone())
                .flatten(),
            session_credential_id: (!profile.use_global_proxy)
                .then(|| profile.proxy_credential_id.clone())
                .flatten(),
            prompts: ssh_password_prompts.clone(),
            epoch,
            owner: owner.clone(),
        });
    match profile.transport {
        TransportKind::Local => {
            let (master, writer, stop) =
                start_local_reader(profile, size, generation, events, child_pid)?;
            Ok(ConnectionTransport::Local {
                master: Some(master),
                writer,
                stop,
            })
        }
        TransportKind::Ssh => Ok(ConnectionTransport::Ssh(
            ssh_transport::SshTransport::start(
                profile,
                size,
                generation,
                events,
                ssh_prompts,
                ssh_password_prompts,
                epoch,
                owner,
                initial_password,
                jump_passwords,
            )?,
        )),
        TransportKind::RawTcp => Ok(ConnectionTransport::Tcp(tcp::TcpTransport::start(
            profile.host.clone(),
            profile.port,
            generation,
            events,
            profile.proxy.clone(),
            proxy_auth,
        ))),
        TransportKind::Telnet => Ok(ConnectionTransport::Tcp(tcp::TcpTransport::start_telnet(
            profile.host.clone(),
            profile.port,
            generation,
            events,
            size,
            profile.term_name().to_owned(),
            profile.proxy.clone(),
            proxy_auth,
        ))),
        TransportKind::Serial if profile.proxy == ProxySpec::None => {
            Ok(ConnectionTransport::Serial(serial::SerialTransport::start(
                profile.host.clone(),
                profile.serial.clone(),
                generation,
                events,
            )))
        }
        TransportKind::Serial => anyhow::bail!("Serial proxy is invalid; no connection was made."),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_session_worker(
    profile: ConnectionProfile,
    initial_size: TerminalGridSize,
    mut emulator: TerminalEmulator,
    spawn_real_pty: bool,
    cmd_rx: Receiver<SessionCommand>,
    event_tx: Sender<SessionEvent>,
    latest_frame: Arc<RwLock<Arc<TerminalSnapshot>>>,
    agent_status: Arc<RwLock<Option<term_agent::AgentStatus>>>,
    agent_viewed: Arc<AtomicBool>,
    agent_alert: Arc<AtomicU64>,
    status: Arc<SessionStatus>,
    child_pid: Arc<AtomicU32>,
    input_budget: Arc<Mutex<InputBudget>>,
    input_error_pending: Arc<AtomicBool>,
    input_epoch: Arc<AtomicU64>,
    lifecycle: Arc<Mutex<Option<SessionCommand>>>,
    control_error_pending: Arc<AtomicBool>,
    pending_search: Arc<Mutex<Option<String>>>,
    ssh_prompts: Sender<SessionHostKeyPrompt>,
    ssh_password_prompts: Sender<SessionPasswordPrompt>,
    initial_password: Option<zeroize::Zeroizing<String>>,
    mut jump_passwords: Vec<SshJumpPassword>,
) {
    let (pty_tx, pty_rx) = async_channel::bounded::<WorkerByteEvent>(512);
    let mut transport: Option<ConnectionTransport> = None;
    let mut generation = 0_u64;
    let mut active_input_epoch = 0_u64;
    let mut grid_size = initial_size;
    let mut agent = term_agent::Detector::new(grid_size.cols, grid_size.rows);
    let mut agent_tick = std::time::Instant::now();
    let mut notifier = term_agent::TurnNotifier::default();
    let mut agent_screen_cleared = false;

    if spawn_real_pty {
        match open_transport(
            &profile,
            grid_size,
            generation,
            pty_tx.clone(),
            &child_pid,
            ssh_prompts.clone(),
            ssh_password_prompts.clone(),
            active_input_epoch,
            input_epoch.clone(),
            initial_password,
            std::mem::take(&mut jump_passwords),
        ) {
            Ok(connection) => {
                let connected = matches!(connection, ConnectionTransport::Local { .. });
                install_agent_probe(&mut agent, &connection, &child_pid);
                transport = Some(connection);
                if connected {
                    status.set_online(active_input_epoch, &event_tx);
                }
            }
            Err(error) => {
                let safe_error = sanitized_error_text(&error.to_string());
                let _ = emulator
                    .feed_bytes(format!("\r\n[Connection failed: {safe_error}]\r\n").as_bytes());
                status.set(SessionRuntimeState::Disconnected, &event_tx);
                publish_snapshot(&mut emulator, true, &latest_frame, &event_tx);
            }
        }
    }

    if !spawn_real_pty {
        // Explicit offline preview only; never used for real desktop remote sessions.
        let banner = format!(
            "\x1b]2;{} ({})\x07\x1b]7;file://localhost{}\x07\x1b[1;38;2;201;210;94m● MetroTerm\x1b[0m · \x1b[38;2;102;217;239malacritty_terminal 0.26.0\x1b[0m · \x1b[1m{}\x1b[0m [{}]\r\nSimulated endpoint (not connected): \x1b[38;2;255;170;92m{}\x1b[0m\r\n\x1b[38;2;134;180;43m{}@{}\x1b[0m:\x1b[38;2;129;154;255m~\x1b[0m$ ",
            profile.name,
            profile.transport.badge(),
            profile
                .initial_cwd
                .as_ref()
                .map_or("/home/user".to_owned(), |p| p.display().to_string()),
            profile.name,
            profile.transport.badge(),
            profile.endpoint_summary(),
            if profile.username.is_empty() {
                "ops"
            } else {
                &profile.username
            },
            profile.host,
        );
        let fx = emulator.feed_bytes(banner.as_bytes());
        forward_side_effects(&fx, None, &mut emulator, &event_tx);
        status.set_online(active_input_epoch, &event_tx);
        publish_snapshot(&mut emulator, true, &latest_frame, &event_tx);
    }

    loop {
        if cmd_rx.is_closed() && cmd_rx.is_empty() {
            transport.take();
            child_pid.store(0, Ordering::Relaxed);
            status.set(SessionRuntimeState::Disconnected, &event_tx);
            return;
        }
        if cmd_rx.is_empty() && pty_rx.is_empty() && lifecycle.lock().is_none() {
            thread::sleep(Duration::from_millis(4));
        }

        let mut dirty = false;
        let mut force_snap = false;
        if let Some(query) = pending_search.lock().take() {
            if let Err(error) = emulator.set_search(&query) {
                let _ = event_tx.try_send(SessionEvent::Error(format!(
                    "Terminal search failed: {error}"
                )));
            }
            dirty = true;
            force_snap = true;
        }
        if input_error_pending.swap(false, Ordering::AcqRel) {
            let _ = emulator.feed_bytes(b"\r\n[Input queue full or input exceeds 64 KiB; nothing was sent for that input.]\r\n");
            dirty = true;
        }
        if control_error_pending.swap(false, Ordering::AcqRel) {
            let message = "Session command queue is full; an operation was rejected.";
            let _ = emulator.feed_bytes(format!("\r\n[{message}]\r\n").as_bytes());
            let _ = event_tx.try_send(SessionEvent::Error(message.to_owned()));
            dirty = true;
        }

        // Drain up to 64 PTY chunks in one batch so heavy output coalesces into 1 render snapshot
        for _ in 0..64 {
            let Ok(byte_ev) = pty_rx.try_recv() else {
                break;
            };
            let Some(byte_ev) = current_byte_event(byte_ev, generation) else {
                continue;
            };
            match byte_ev {
                WorkerByteEvent::PtyOutput(_, bytes) => {
                    agent.feed(&bytes);
                    let fx = emulator.feed_bytes(&bytes);
                    forward_side_effects(&fx, transport.as_ref(), &mut emulator, &event_tx);
                    dirty = true;
                }
                WorkerByteEvent::SshConnected(_) => {
                    status.set_online(active_input_epoch, &event_tx);
                }
                WorkerByteEvent::SshEof(_) => {
                    transport.take();
                    status.set(SessionRuntimeState::Disconnected, &event_tx);
                    let _ = emulator.feed_bytes(b"\r\n[SSH channel closed]\r\n");
                    dirty = true;
                }
                WorkerByteEvent::SshNotice(_, notice) => {
                    let _ = emulator.feed_bytes(format!("\r\n[SSH: {notice}]\r\n").as_bytes());
                    dirty = true;
                }
                WorkerByteEvent::SshError(_, error) => {
                    transport.take();
                    status.set(SessionRuntimeState::Disconnected, &event_tx);
                    let safe_error = sanitized_error_text(&error);
                    let _ = emulator.feed_bytes(
                        format!("\r\n[SSH connection error: {safe_error}]\r\n").as_bytes(),
                    );
                    dirty = true;
                }
                WorkerByteEvent::TcpConnected(_) => {
                    status.set_online(active_input_epoch, &event_tx);
                }
                WorkerByteEvent::TcpReadClosed(_) => {
                    // A peer may half-close its send side while continuing to receive.
                    status.set(SessionRuntimeState::ReadClosed, &event_tx);
                    let _ = emulator.feed_bytes(format!("\r\n[{} peer closed its output; local input remains enabled and writes may fail.]\r\n", profile.transport.badge()).as_bytes());
                    dirty = true;
                }
                WorkerByteEvent::TcpError(_, error) => {
                    transport.take();
                    status.set(SessionRuntimeState::Disconnected, &event_tx);
                    let safe_error = sanitized_error_text(&error);
                    let _ = emulator.feed_bytes(
                        format!(
                            "\r\n[{} connection error: {safe_error}]\r\n",
                            profile.transport.badge()
                        )
                        .as_bytes(),
                    );
                    dirty = true;
                }
                WorkerByteEvent::PtyError(_, error) => {
                    generation = generation.wrapping_add(1);
                    transport.take();
                    child_pid.store(0, Ordering::Relaxed);
                    status.set(SessionRuntimeState::Disconnected, &event_tx);
                    let safe_error = sanitized_error_text(&error);
                    let _ = emulator
                        .feed_bytes(format!("\r\n[PTY I/O error: {safe_error}]\r\n").as_bytes());
                    dirty = true;
                }
                WorkerByteEvent::PtyEof(_, code) => {
                    transport.take();
                    child_pid.store(0, Ordering::Relaxed);
                    status.set(SessionRuntimeState::Disconnected, &event_tx);
                    let _ = event_tx.try_send(SessionEvent::Exited(code));
                }
            }
        }

        // Bound work per frame even if input producers continuously enqueue commands.
        //
        // 控制令优先：`lifecycle` 是一个「优先槽」，不是与 `cmd_rx` 重复的通道。
        // `request_lifecycle()` 把 Disconnect/Reconnect/Shutdown 写入该槽，本循环每轮先取它、
        // 取空后才消费普通命令队列 `cmd_rx`。这样控制令无需排队即可插队，且由下方
        // `SessionCommand::{Reconnect,Disconnect,Shutdown}` 分支统一处理——两者共用同一 match，
        // 因此这些分支并非死代码。新增控制类命令请继续走 `lifecycle`，不要塞进 `cmd_rx`。
        for _ in 0..128 {
            let pending = lifecycle.lock().take();
            let cmd = match pending {
                Some(cmd) => cmd,
                None => match cmd_rx.try_recv() {
                    Ok(cmd) => cmd,
                    Err(_) => break,
                },
            };
            if let Some(bytes) = cmd.input_bytes() {
                input_budget.lock().release(bytes);
            }
            if let Some(epoch) = cmd.input_epoch() {
                // Input captured before a disconnect/reconnect must never reach a later connection.
                if epoch != active_input_epoch || epoch != input_epoch.load(Ordering::Acquire) {
                    continue;
                }
            }
            match cmd {
                SessionCommand::WriteRaw(_, _)
                | SessionCommand::Key(_, _)
                | SessionCommand::Mouse(_, _)
                | SessionCommand::Focus(_, _)
                | SessionCommand::Paste(_, _)
                    if !matches!(
                        status.get(),
                        SessionRuntimeState::Online | SessionRuntimeState::ReadClosed
                    ) => {}
                SessionCommand::WriteRaw(_, bytes) => {
                    notifier.input(&bytes);
                    if !emulator.is_viewport_active() {
                        emulator.scroll(ScrollCommand::Bottom);
                        dirty = true;
                        force_snap = true;
                    }
                    write_or_loopback(
                        &bytes,
                        transport.as_ref(),
                        &mut emulator,
                        &profile,
                        &mut dirty,
                    );
                }
                SessionCommand::Key(_, key_in) => {
                    if key_in.action != term_vt::VtKeyAction::Release
                        && !emulator.is_viewport_active()
                    {
                        emulator.scroll(ScrollCommand::Bottom);
                        dirty = true;
                        force_snap = true;
                    }
                    match emulator.encode_key(&key_in) {
                        Ok(encoded) if !encoded.is_empty() => {
                            if key_in.action != term_vt::VtKeyAction::Release {
                                notifier.input(&encoded);
                            }
                            write_or_loopback(
                                &encoded,
                                transport.as_ref(),
                                &mut emulator,
                                &profile,
                                &mut dirty,
                            );
                        }
                        Ok(_) => {}
                        Err(error) => {
                            let _ = event_tx.try_send(SessionEvent::Error(format!(
                                "Terminal keyboard input failed: {error}"
                            )));
                        }
                    }
                }
                SessionCommand::Mouse(_, mouse_in) => match emulator.encode_mouse(&mouse_in) {
                    Ok(encoded) if !encoded.is_empty() => {
                        write_or_loopback(
                            &encoded,
                            transport.as_ref(),
                            &mut emulator,
                            &profile,
                            &mut dirty,
                        );
                    }
                    Ok(_) => {}
                    Err(error) => {
                        let _ = event_tx.try_send(SessionEvent::Error(format!(
                            "Terminal mouse input failed: {error}"
                        )));
                    }
                },
                SessionCommand::Focus(_, focused) => {
                    let encoded = emulator.encode_focus(focused);
                    if !encoded.is_empty() {
                        write_or_loopback(
                            encoded,
                            transport.as_ref(),
                            &mut emulator,
                            &profile,
                            &mut dirty,
                        );
                    }
                }
                SessionCommand::Paste(_, text) => {
                    if !emulator.is_viewport_active() {
                        emulator.scroll(ScrollCommand::Bottom);
                        dirty = true;
                        force_snap = true;
                    }
                    let bytes = emulator.encode_paste(&text);
                    notifier.input(&bytes);
                    write_or_loopback(
                        &bytes,
                        transport.as_ref(),
                        &mut emulator,
                        &profile,
                        &mut dirty,
                    );
                }
                SessionCommand::Resize(size) => {
                    grid_size = size;
                    agent.resize(size.cols, size.rows);
                    if let Some(connection) = transport.as_ref() {
                        if let Err(error) = connection.resize(size) {
                            let _ = event_tx.try_send(SessionEvent::Error(format!(
                                "Terminal resize failed: {error}"
                            )));
                        }
                    }
                    if let Ok(fx) = emulator.resize(size) {
                        forward_side_effects(&fx, transport.as_ref(), &mut emulator, &event_tx);
                        dirty = true;
                        force_snap = true;
                    }
                }
                SessionCommand::Scroll(scroll) => {
                    emulator.scroll(scroll);
                    dirty = true;
                    force_snap = true;
                }
                SessionCommand::ApplyScheme(new_scheme) => {
                    if emulator.apply_scheme(new_scheme).is_ok() {
                        dirty = true;
                        force_snap = true;
                    }
                }
                SessionCommand::ClearScreen => {
                    if transport.is_some() {
                        write_or_loopback(
                            b"\x0c",
                            transport.as_ref(),
                            &mut emulator,
                            &profile,
                            &mut dirty,
                        );
                    } else {
                        let clear: &[u8] = if spawn_real_pty {
                            b"\x1b[2J\x1b[H"
                        } else {
                            b"\x1b[2J\x1b[H$ "
                        };
                        let _ = emulator.feed_bytes(clear);
                        dirty = true;
                        force_snap = true;
                    }
                }
                SessionCommand::ClearScrollback => match emulator.clear_scrollback() {
                    Ok(()) => {
                        dirty = true;
                        force_snap = true;
                    }
                    Err(error) => {
                        let _ = event_tx.try_send(SessionEvent::Error(format!(
                            "Clear scrollback failed: {error}"
                        )));
                    }
                },
                SessionCommand::NavigateSearch { older } => {
                    if let Err(error) = emulator.navigate_search(older) {
                        let _ = event_tx.try_send(SessionEvent::Error(format!(
                            "Terminal search failed: {error}"
                        )));
                    }
                    dirty = true;
                    force_snap = true;
                }
                SessionCommand::CaptureAllSelection { reply } => {
                    let result = (|| {
                        let text = emulator.retained_text().map_err(|e| e.to_string())?;
                        let snapshot = emulator.snapshot(true).map_err(|e| e.to_string())?;
                        *latest_frame.write() = snapshot.clone();
                        let _ = event_tx.try_send(SessionEvent::FrameUpdated(snapshot.revision));
                        Ok((snapshot, text))
                    })();
                    let _ = reply.try_send(result);
                }
                SessionCommand::CaptureLogicalLine {
                    expected,
                    row,
                    reply,
                } => {
                    let result = (|| {
                        let current = emulator.snapshot(true).map_err(|e| e.to_string())?;
                        if !expected.same_viewport_row(&current, row) {
                            return Err("Terminal row changed".to_owned());
                        }
                        emulator
                            .viewport_logical_line(row)
                            .map_err(|e| e.to_string())
                    })();
                    let _ = reply.try_send(result);
                }
                SessionCommand::CaptureRecent { epoch, rows, reply } => {
                    if reply.is_closed() {
                        continue;
                    }
                    let current = || {
                        epoch == active_input_epoch
                            && epoch == input_epoch.load(Ordering::Acquire)
                            && epoch == status.online_epoch.load(Ordering::Acquire)
                            && matches!(
                                status.get(),
                                SessionRuntimeState::Online | SessionRuntimeState::ReadClosed
                            )
                    };
                    let result = if current() {
                        let value = emulator
                            .recent_text(rows, 48 * 1024)
                            .map_err(|error| error.to_string());
                        if current() {
                            value
                        } else {
                            Err("Session changed".into())
                        }
                    } else {
                        Err("Session changed".into())
                    };
                    let _ = reply.try_send(result);
                }
                SessionCommand::ExportRetained { ansi, reply } => {
                    let result = if ansi {
                        emulator.retained_ansi()
                    } else {
                        emulator.retained_text()
                    }
                    .map_err(|error| error.to_string());
                    let _ = reply.try_send(result);
                }
                SessionCommand::Reconnect(epoch) => {
                    if epoch != input_epoch.load(Ordering::Acquire) {
                        continue;
                    }
                    active_input_epoch = epoch;
                    generation = generation.wrapping_add(1);
                    reset_agent(
                        &mut agent,
                        &agent_status,
                        &agent_alert,
                        &mut notifier,
                        grid_size,
                    );
                    transport.take();
                    child_pid.store(0, Ordering::Relaxed);
                    status.set(SessionRuntimeState::Connecting, &event_tx);
                    emulator.scroll(ScrollCommand::Bottom);
                    let _ =
                        emulator.feed_bytes("\r\n\x1b[2m── reconnecting ──\x1b[0m\r\n".as_bytes());
                    if !spawn_real_pty {
                        let _ = emulator.feed_bytes(b"$ ");
                        status.set_online(active_input_epoch, &event_tx);
                    } else {
                        match open_transport(
                            &profile,
                            grid_size,
                            generation,
                            pty_tx.clone(),
                            &child_pid,
                            ssh_prompts.clone(),
                            ssh_password_prompts.clone(),
                            active_input_epoch,
                            input_epoch.clone(),
                            None,
                            Vec::new(),
                        ) {
                            Ok(connection) => {
                                let connected =
                                    matches!(connection, ConnectionTransport::Local { .. });
                                install_agent_probe(&mut agent, &connection, &child_pid);
                                transport = Some(connection);
                                if connected {
                                    status.set_online(active_input_epoch, &event_tx);
                                }
                            }
                            Err(error) => {
                                let safe_error = sanitized_error_text(&error.to_string());
                                let _ = emulator.feed_bytes(
                                    format!("[Reconnect failed: {safe_error}]\r\n").as_bytes(),
                                );
                                status.set(SessionRuntimeState::Disconnected, &event_tx);
                            }
                        }
                    }
                    dirty = true;
                    force_snap = true;
                }
                SessionCommand::Disconnect(epoch) => {
                    if epoch != input_epoch.load(Ordering::Acquire) {
                        continue;
                    }
                    active_input_epoch = epoch;
                    generation = generation.wrapping_add(1);
                    reset_agent(
                        &mut agent,
                        &agent_status,
                        &agent_alert,
                        &mut notifier,
                        grid_size,
                    );
                    transport.take();
                    child_pid.store(0, Ordering::Relaxed);
                    status.set(SessionRuntimeState::Disconnected, &event_tx);
                }
                SessionCommand::Shutdown => {
                    // Drop queued reply senders so pending captures fail instead of hanging.
                    cmd_rx.close();
                    while cmd_rx.try_recv().is_ok() {}
                    transport.take();
                    child_pid.store(0, Ordering::Relaxed);
                    status.set(SessionRuntimeState::Disconnected, &event_tx);
                    return;
                }
            }
        }

        if agent_tick.elapsed() >= Duration::from_millis(100) {
            agent_tick = std::time::Instant::now();
            if status.get() == SessionRuntimeState::Disconnected {
                if !agent_screen_cleared {
                    agent = term_agent::Detector::new(grid_size.cols, grid_size.rows);
                    notifier = term_agent::TurnNotifier::default();
                    agent_alert.store(0, Ordering::Release);
                    agent_screen_cleared = true;
                }
            } else {
                agent_screen_cleared = false;
            }
            let next = if matches!(
                status.get(),
                SessionRuntimeState::Online | SessionRuntimeState::ReadClosed
            ) {
                agent.tick(agent_viewed.load(Ordering::Acquire))
            } else {
                None
            };
            if notifier.observe(next) {
                agent_alert.fetch_add(1, Ordering::AcqRel);
            }
            *agent_status.write() = next;
        }
        if let Some(effects) = emulator.poll_synchronized_output() {
            forward_side_effects(&effects, transport.as_ref(), &mut emulator, &event_tx);
            dirty = true;
            force_snap = true;
        }
        if emulator.advance_animations() {
            dirty = true;
            force_snap = true;
        }
        // `dirty` also covers viewport scroll, search navigation and style
        // changes. The VT engine already invalidates search when its grid or
        // history changes, so restarting on every repaint loses the selection.
        if emulator.advance_search(false) {
            dirty = true;
            force_snap = true;
        }
        if dirty {
            publish_snapshot(&mut emulator, force_snap, &latest_frame, &event_tx);
        }
    }
}

pub(crate) fn reset_agent(
    agent: &mut term_agent::Detector,
    agent_status: &RwLock<Option<term_agent::AgentStatus>>,
    agent_alert: &AtomicU64,
    notifier: &mut term_agent::TurnNotifier,
    grid_size: TerminalGridSize,
) {
    *agent = term_agent::Detector::new(grid_size.cols, grid_size.rows);
    *agent_status.write() = None;
    agent_alert.store(0, Ordering::Release);
    *notifier = term_agent::TurnNotifier::default();
}

pub(crate) fn install_agent_probe(
    detector: &mut term_agent::Detector,
    connection: &ConnectionTransport,
    child_pid: &AtomicU32,
) {
    #[cfg(unix)]
    if let ConnectionTransport::Local {
        master: Some(master),
        ..
    } = connection
    {
        if let Some(fd) = master.as_raw_fd() {
            if let Some(probe) = term_agent::Probe::new(fd, Some(child_pid.load(Ordering::Relaxed)))
            {
                detector.set_probe(probe);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (detector, connection, child_pid);
}

pub(crate) fn write_or_loopback(
    bytes: &[u8],
    transport: Option<&ConnectionTransport>,
    emulator: &mut TerminalEmulator,
    profile: &ConnectionProfile,
    dirty: &mut bool,
) {
    if let Some(connection) = transport {
        match connection.send(bytes) {
            Ok(()) if connection.local_echo(profile) => {
                let _ = emulator.feed_bytes(bytes);
                *dirty = true;
            }
            Ok(()) => {}
            Err(error) => {
                let _ = emulator.feed_bytes(format!("\r\n[{error}]\r\n").as_bytes());
                *dirty = true;
            }
        }
    } else {
        // Interactive local echo for disconnected/simulated remote tabs so Sender & typing are testable offline
        for &b in bytes {
            match b {
                b'\r' | b'\n' => {
                    let prompt = format!(
                        "\r\n\x1b[38;2;134;180;43m{}@{}\x1b[0m:\x1b[38;2;129;154;255m~\x1b[0m$ ",
                        if profile.username.is_empty() {
                            "ops"
                        } else {
                            &profile.username
                        },
                        profile.host
                    );
                    let _ = emulator.feed_bytes(prompt.as_bytes());
                }
                0x7f | 0x08 => {
                    let _ = emulator.feed_bytes(b"\x08 \x08");
                }
                0x03 => {
                    let _ = emulator.feed_bytes(b"^C\r\n$ ");
                }
                _ => {
                    let _ = emulator.feed_bytes(&[b]);
                }
            }
        }
        *dirty = true;
    }
}

pub(crate) fn forward_side_effects(
    fx: &term_vt::VtSideEffects,
    transport: Option<&ConnectionTransport>,
    emulator: &mut TerminalEmulator,
    event_tx: &Sender<SessionEvent>,
) {
    if !fx.pty_replies.is_empty() {
        if let Some(connection) = transport {
            if let Err(error) = connection.send(&fx.pty_replies) {
                let _ = emulator.feed_bytes(format!("\r\n[{error}]\r\n").as_bytes());
                let _ = event_tx.try_send(SessionEvent::Error(error.to_owned()));
            }
        }
    }
    if let Some(title) = &fx.title_changed {
        let _ = event_tx.try_send(SessionEvent::TitleChanged(title.clone()));
    }
    if let Some(cwd) = &fx.cwd_changed {
        let _ = event_tx.try_send(SessionEvent::CwdChanged(cwd.clone()));
    }
    if fx.bells > 0 {
        let _ = event_tx.try_send(SessionEvent::Bell);
    }
    for clip in &fx.clipboard_writes {
        let _ = event_tx.try_send(SessionEvent::ClipboardWrite(clip.clone()));
    }
}

pub(crate) fn publish_snapshot(
    emulator: &mut TerminalEmulator,
    force: bool,
    latest_frame: &Arc<RwLock<Arc<TerminalSnapshot>>>,
    event_tx: &Sender<SessionEvent>,
) {
    if let Ok(snap) = emulator.snapshot(force) {
        let rev = snap.revision;
        *latest_frame.write() = snap;
        let _ = event_tx.try_send(SessionEvent::FrameUpdated(rev));
    }
}

pub(crate) type OpenedPty = (
    Box<dyn MasterPty + Send>,
    Box<dyn Write + Send>,
    Box<dyn Read + Send>,
    Box<dyn portable_pty::Child + Send + Sync>,
    shell_integration::InjectionDir,
);

/// Terminal types that implement the Kitty graphics protocol. Claude Code needs
/// an explicit opt-in before it draws images there, so callers export its force
/// variable when one of these is selected.
pub(crate) fn term_is_kitty_like(term: &str) -> bool {
    let term = term.trim();
    term.eq_ignore_ascii_case("xterm-kitty") || term.eq_ignore_ascii_case("xterm-ghostty")
}

pub(crate) fn open_local_pty(
    profile: &ConnectionProfile,
    size: TerminalGridSize,
) -> Result<OpenedPty> {
    let pty_system = native_pty_system();
    let pair = pty_system.openpty(PtySize {
        rows: size.rows,
        cols: size.cols,
        pixel_width: size.cols.saturating_mul(size.cell_width_px),
        pixel_height: size.rows.saturating_mul(size.cell_height_px),
    })?;

    #[cfg(not(windows))]
    let shell = profile
        .shell
        .clone()
        .or_else(|| std::env::var("SHELL").ok().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| "/bin/sh".to_owned());
    #[cfg(windows)]
    let shell = profile
        .shell
        .clone()
        .or_else(|| {
            std::env::var("COMSPEC")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| "cmd.exe".to_owned());
    let mut cmd = CommandBuilder::new(&shell);
    // Applied before the cwd and environment below: an argv-replacing
    // injection rebuilds the builder, which would otherwise discard them.
    let injection = shell_integration::setup(profile.shell.as_deref(), &[], false);
    // Owns the generated startup files. Dropped on any early return below, and
    // handed to the reader thread on success so it outlives shell startup and
    // is removed only after the child is reaped.
    let integration_dir =
        shell_integration::InjectionDir::new(injection.as_ref().and_then(|i| i.dir.clone()));
    if let Some(injection) = &injection {
        shell_integration::apply_shell_integration(&mut cmd, &shell, injection);
    }
    if let Some(cwd) = &profile.initial_cwd {
        if cwd.exists() {
            cmd.cwd(cwd);
        }
    }
    cmd.env("TERM", profile.term_name());
    cmd.env("COLORTERM", "truecolor");
    cmd.env("TERM_PROGRAM", "MetroTerm");
    cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
    // Claude Code 2.x only takes its experimental Kitty image path when this
    // opt-in variable is set, even when `TERM` advertises a Kitty/Ghostty
    // terminal. Export it for those types so images (e.g. the cc-skin-pro
    // portrait) render; the variable is ignored by other programs.
    if term_is_kitty_like(profile.term_name()) {
        cmd.env("CLAUDE_CODE_FORCE_TERMINAL_IMAGES", "1");
    }

    pty_io::make_nonblocking(pair.master.as_ref())?;
    let reader = pair.master.try_clone_reader()?;
    #[cfg(unix)]
    let writer: Box<dyn Write + Send> = {
        use std::os::fd::FromRawFd;
        let fd = pair
            .master
            .as_raw_fd()
            .ok_or_else(|| std::io::Error::other("PTY master has no file descriptor"))?;
        // SAFETY: fd is a valid borrowed master descriptor; fcntl creates an
        // owned duplicate atomically marked close-on-exec for the child shell.
        let duplicated = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
        if duplicated < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: `duplicated` is newly owned and transferred exactly once to File.
        Box::new(unsafe { std::fs::File::from_raw_fd(duplicated) })
    };
    #[cfg(not(unix))]
    let writer = pair.master.take_writer()?;
    let child = pair.slave.spawn_command(cmd)?;
    drop(pair.slave);
    Ok((pair.master, writer, reader, child, integration_dir))
}
