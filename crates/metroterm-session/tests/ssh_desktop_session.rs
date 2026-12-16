//! Desktop session-worker SSH integration, using the disposable sshd fixture.
use metroterm_session::{
    ConnectionProfile, SessionRuntimeState, TerminalSessionHandle, TransportKind,
};
use metroterm_theme::TerminalScheme;
use metroterm_vt::TerminalGridSize;
use std::time::{Duration, Instant};

fn wait(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "session operation timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn contains(session: &TerminalSessionHandle, marker: &str) -> bool {
    session
        .snapshot()
        .rows
        .iter()
        .any(|row| row.text.contains(marker))
}
#[test]
#[ignore = "requires disposable sshd and agent fixture"]
fn desktop_ssh_session_connects_only_after_host_approval_and_reconnects() {
    if std::env::var_os("METROTERM_TEST_SESSION_CHILD").is_none() {
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "desktop_ssh_session_connects_only_after_host_approval_and_reconnects",
                "--ignored",
                "--nocapture",
            ])
            .env("METROTERM_TEST_SESSION_CHILD", "1")
            .env("HOME", home.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::Ssh;
    profile.host = "127.0.0.1".into();
    profile.port = std::env::var("METROTERM_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    profile.username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
    let session = TerminalSessionHandle::spawn(
        "ssh-desktop-test",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let old = session.ssh_host_key_prompts().recv_blocking().unwrap();
    session.reconnect();
    assert!(!session.ssh_prompt_is_current(&old));
    assert!(!session.answer_ssh_prompt(old, true));
    let old = session.ssh_host_key_prompts().recv_blocking().unwrap();
    session.disconnect();
    assert!(!session.answer_ssh_prompt(old, true));
    wait(|| session.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(
        !std::path::Path::new(&std::env::var("HOME").unwrap())
            .join(".metrotermGpu/ssh/known_hosts")
            .exists()
    );
    session.reconnect();
    let prompt = session.ssh_host_key_prompts().recv_blocking().unwrap();
    assert_eq!(session.runtime_state(), SessionRuntimeState::Connecting);
    assert_eq!(prompt.identity.host, "127.0.0.1");
    assert!(session.ssh_prompt_is_current(&prompt));
    let other = TerminalSessionHandle::spawn(
        "other",
        ConnectionProfile::local_default(),
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        false,
    )
    .unwrap();
    assert!(!other.ssh_prompt_is_current(&prompt));
    other.shutdown();
    assert!(session.answer_ssh_prompt(prompt, true));
    wait(|| session.is_alive() || session.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(
        session.is_alive(),
        "SSH did not connect: {:?}",
        session
            .snapshot()
            .rows
            .iter()
            .map(|r| r.text.as_ref())
            .collect::<Vec<_>>()
    );
    session.send_raw(b"stty -echo; printf 'DESKTOP_%s\\n' OK\n");
    wait(|| contains(&session, "DESKTOP_OK"));
    // Exercise the same application-cursor, Unicode and bracketed-paste paths
    // over a real SSH channel, not just the local PTY or a mock transport.
    session.send_raw(
        br#"python3 - <<'PY'
import os,select,termios,tty,time
fd=os.open('/dev/tty',os.O_RDWR)
old=termios.tcgetattr(fd)
try:
 tty.setraw(fd)
 os.write(fd,b'\x1b[?1049h\x1b[?1h\x1b[?2004h'+b'SSH_'+b'TUI_READY')
 data=b''
 end=time.monotonic()+5
 while time.monotonic()<end and b'\x1b[201~' not in data:
  if select.select([fd],[],[],0.1)[0]: data+=os.read(fd,1024)
 ok=data==b'\x1bOA'+bytes.fromhex('e78cab')+b'\x1b[200~remote\nvalue\x1b[201~'
finally:
 os.write(fd,b'\x1b[?2004l\x1b[?1l\x1b[?1049l')
 termios.tcsetattr(fd,termios.TCSADRAIN,old)
 os.close(fd)
print(('SSH_'+'TUI_'+'OK') if ok else ('SSH_'+'TUI_'+'FAIL:'+data.hex()))
PY
"#,
    );
    wait(|| contains(&session, "SSH_TUI_READY") && session.snapshot().modes.bracketed_paste);
    session.send_key(metroterm_vt::VtKeyInput {
        key: "up".into(),
        text: None,
        modifiers: metroterm_vt::VtModifiers::default(),
        action: metroterm_vt::VtKeyAction::Press,
    });
    session.send_raw("猫".as_bytes());
    session.send_paste("remote\nvalue");
    wait(|| contains(&session, "SSH_TUI_OK") || contains(&session, "SSH_TUI_FAIL"));
    assert!(
        contains(&session, "SSH_TUI_OK"),
        "{:?}",
        session
            .snapshot()
            .rows
            .iter()
            .map(|r| r.text.as_ref())
            .collect::<Vec<_>>()
    );
    // Screen/OSC-only identification over a real SSH PTY (no local foreground probe).
    session.send_raw(br#"python3 -c 'import sys,time; print("\033]0;grok\007", end="", flush=True); input(); print("\033]9;4;1;-1\007", end="", flush=True); time.sleep(1); print("\033]9;4;0;0\007", end="", flush=True); time.sleep(8)'
"#);
    wait(|| {
        session
            .agent_status()
            .is_some_and(|s| s.id == "grok" && s.state == "idle")
    });
    assert!(!session.take_agent_done());
    session.send_raw(b"private prompt\r".to_vec());
    wait(|| session.agent_status().is_some_and(|s| s.state == "working"));
    wait(|| session.agent_status().is_some_and(|s| s.state == "done"));
    assert!(session.take_agent_done());
    assert!(!session.take_agent_done());
    session.disconnect();
    wait(|| session.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(session.agent_status().is_none());
    session.reconnect();
    wait(|| session.is_alive());
    assert!(session.agent_status().is_none());
    assert!(session.ssh_host_key_prompts().try_recv().is_err());
    session.send_raw(b"stty -echo; printf 'RECONNECTED_%s\\n' OK\n");
    wait(|| contains(&session, "RECONNECTED_OK"));
    session.shutdown();
}

#[test]
#[ignore = "requires disposable sshd and encrypted key fixture"]
fn desktop_private_key_with_passphrase_retries() {
    use metroterm_session::SessionAuthPromptKind;
    use zeroize::Zeroizing;
    if std::env::var_os("METROTERM_PRIVATE_CHILD").is_none() {
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "desktop_private_key_with_passphrase_retries",
                "--ignored",
                "--nocapture",
            ])
            .env("METROTERM_PRIVATE_CHILD", "1")
            .env("HOME", home.path())
            .env_remove("SSH_AUTH_SOCK")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::Ssh;
    profile.host = "127.0.0.1".into();
    profile.port = std::env::var("METROTERM_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    profile.username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
    let session = TerminalSessionHandle::spawn(
        "private",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let mut host = None;
    wait(|| {
        host = session.ssh_host_key_prompts().try_recv().ok();
        host.is_some()
    });
    assert!(session.answer_ssh_prompt(host.unwrap(), true));
    let mut prompt = None;
    for attempt in 1..=2 {
        wait(|| {
            prompt = session.ssh_password_prompts().try_recv().ok();
            prompt.is_some()
        });
        let method = prompt.take().unwrap();
        assert_eq!(method.attempt, attempt);
        assert!(session.choose_ssh_private_key(method));
        wait(|| {
            prompt = session.ssh_password_prompts().try_recv().ok();
            prompt.is_some()
        });
        let path = prompt.take().unwrap();
        assert!(matches!(path.kind, SessionAuthPromptKind::PrivateKeyPath));
        assert!(session.answer_ssh_password(
            path,
            Some(Zeroizing::new(
                std::env::var("METROTERM_TEST_SSH_KEY").unwrap()
            ))
        ));
        wait(|| {
            prompt = session.ssh_password_prompts().try_recv().ok();
            prompt.is_some()
        });
        let phrase = prompt.take().unwrap();
        assert!(matches!(
            phrase.kind,
            SessionAuthPromptKind::PrivateKeyPassphrase
        ));
        let secret = if attempt == 1 {
            "wrong-passphrase"
        } else {
            "test-passphrase"
        };
        assert!(session.answer_ssh_password(phrase, Some(Zeroizing::new(secret.into()))));
    }
    wait(|| session.is_alive() || session.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(session.is_alive());
    session.send_raw(b"stty -echo; printf 'KEY_%s\\n' VERIFIED\n");
    wait(|| contains(&session, "KEY_VERIFIED"));
    session.shutdown();
}

#[test]
#[ignore = "requires disposable sshd and agent fixture"]
fn desktop_tabs_share_connection_but_close_and_resize_independently() {
    if std::env::var_os("METROTERM_SHARED_CHILD").is_none() {
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "desktop_tabs_share_connection_but_close_and_resize_independently",
                "--ignored",
                "--nocapture",
            ])
            .env("METROTERM_SHARED_CHILD", "1")
            .env("HOME", home.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    fn connection_marker(session: &TerminalSessionHandle, label: &str) -> String {
        session.send_raw(
            format!("stty -echo; printf '\\n{label}:%s\\n' \"$SSH_CONNECTION\"\n").into_bytes(),
        );
        let prefix = format!("{label}:127.");
        wait(|| contains(session, &prefix));
        session
            .snapshot()
            .rows
            .iter()
            .find_map(|row| {
                let pos = row.text.find(&prefix)?;
                Some(row.text[pos + label.len() + 1..].trim().to_owned())
            })
            .expect("remote connection marker")
    }
    fn online(session: &TerminalSessionHandle) {
        wait(|| session.is_alive() || session.runtime_state() == SessionRuntimeState::Disconnected);
        assert!(session.is_alive(), "SSH session failed");
    }
    let mut profile = ConnectionProfile::local_default();
    profile.id = "shared-profile".into();
    profile.transport = TransportKind::Ssh;
    profile.host = "127.0.0.1".into();
    profile.port = std::env::var("METROTERM_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    profile.username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
    let open = |id: &str, profile: ConnectionProfile| {
        TerminalSessionHandle::spawn(
            id,
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap()
    };
    let first = open("shared-one", profile.clone());
    let mut prompt = None;
    wait(|| {
        prompt = first.ssh_host_key_prompts().try_recv().ok();
        prompt.is_some()
    });
    assert!(first.answer_ssh_prompt(prompt.unwrap(), true));
    online(&first);
    let first_connection = connection_marker(&first, "FIRST_CONNECTION");

    let second = open("shared-two", profile.clone());
    online(&second);
    assert!(second.ssh_host_key_prompts().try_recv().is_err());
    assert!(second.ssh_password_prompts().try_recv().is_err());
    assert_eq!(
        first_connection,
        connection_marker(&second, "SECOND_CONNECTION")
    );
    let lease = first
        .shared_ssh()
        .expect("live tab must provide an SSH lease");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut sftp = lease.open_session().await.unwrap();
        sftp.request_subsystem(true, "sftp").await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match sftp.wait().await {
                    Some(russh::ChannelMsg::Success) => break,
                    None | Some(russh::ChannelMsg::Failure | russh::ChannelMsg::Close) => {
                        panic!("SFTP subsystem request failed")
                    }
                    _ => {}
                }
            }
        })
        .await
        .unwrap();
        sftp.close().await.unwrap();

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let echo = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut socket, _) = listener.accept().unwrap();
            let mut input = [0; 11];
            socket.read_exact(&mut input).unwrap();
            socket.write_all(&input).unwrap();
        });
        let mut tunnel = lease.open_direct_tcpip("127.0.0.1", port).await.unwrap();
        tunnel.data(&b"TUNNEL_TEST"[..]).await.unwrap();
        let received = tokio::time::timeout(Duration::from_secs(5), async {
            let mut received = Vec::new();
            while received.len() < 11 {
                match tunnel.wait().await {
                    Some(russh::ChannelMsg::Data { data }) => received.extend_from_slice(&data),
                    None | Some(russh::ChannelMsg::Close) => panic!("forward channel closed early"),
                    _ => {}
                }
            }
            received
        })
        .await
        .unwrap();
        assert_eq!(received, b"TUNNEL_TEST");
        tunnel.close().await.unwrap();
        echo.join().unwrap();
    });
    first.send_raw(b"printf 'FIRST_%s\\n' ONLY\n");
    second.send_raw(b"printf 'SECOND_%s\\n' ONLY\n");
    wait(|| contains(&first, "FIRST_ONLY") && contains(&second, "SECOND_ONLY"));
    assert!(!contains(&first, "SECOND_ONLY"));
    assert!(!contains(&second, "FIRST_ONLY"));

    let size = TerminalGridSize {
        cols: 101,
        rows: 37,
        ..TerminalGridSize::default()
    };
    second.resize(size);
    second.send_raw(b"stty size | sed 's/^/SIZE:/';\n");
    wait(|| contains(&second, "SIZE:37 101"));
    first.shutdown();
    assert!(!lease.is_current());
    assert!(rt.block_on(lease.open_session()).is_err());
    drop(lease);
    second.send_raw(b"printf 'STILL_%s\\n' ONLINE\n");
    wait(|| contains(&second, "STILL_ONLINE"));
    assert!(second.is_alive());

    let third = open("shared-three", profile.clone());
    online(&third);
    assert_eq!(
        first_connection,
        connection_marker(&third, "THIRD_CONNECTION")
    );
    second.disconnect();
    wait(|| second.runtime_state() == SessionRuntimeState::Disconnected);
    third.send_raw(b"printf 'AFTER_%s\\n' DISCONNECT\n");
    wait(|| contains(&third, "AFTER_DISCONNECT"));
    second.reconnect();
    wait(|| second.is_alive());
    assert_eq!(
        first_connection,
        connection_marker(&second, "RECONNECTED_CONNECTION")
    );

    // A changed authentication policy must never reuse an old connection.
    let mut changed_auth = profile.clone();
    changed_auth.ssh_auth = metroterm_session::SshAuthPreference::Agent;
    let auth_separate = open("different-auth", changed_auth);
    online(&auth_separate);
    assert_ne!(
        first_connection,
        connection_marker(&auth_separate, "DIFFERENT_AUTH")
    );

    let mut different = profile.clone();
    different.id = "different-profile".into();
    let separate = open("different", different);
    online(&separate);
    assert_ne!(
        first_connection,
        connection_marker(&separate, "SEPARATE_CONNECTION")
    );
    second.shutdown();
    third.send_raw(b"printf 'FINAL_%s\\n' ONLINE\n");
    wait(|| contains(&third, "FINAL_ONLINE"));
    third.shutdown();
    wait(|| {
        second.runtime_state() == SessionRuntimeState::Disconnected
            && third.runtime_state() == SessionRuntimeState::Disconnected
    });
    let fresh = open("fresh-after-close", profile);
    online(&fresh);
    assert_ne!(
        first_connection,
        connection_marker(&fresh, "FRESH_CONNECTION")
    );
    fresh.shutdown();
    auth_separate.shutdown();
    separate.shutdown();
}

#[test]
#[ignore = "requires disposable sshd and agent fixture"]
fn ssh_connects_and_reuses_connection_through_http_proxy() {
    use metroterm_session::{ProxySpec, SshAuthPreference};
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    if std::env::var_os("METROTERM_PROXY_SSH_CHILD").is_none() {
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "ssh_connects_and_reuses_connection_through_http_proxy",
                "--ignored",
                "--nocapture",
            ])
            .env("METROTERM_PROXY_SSH_CHILD", "1")
            .env("HOME", home.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let ssh_port: u16 = std::env::var("METROTERM_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut client, _) = listener.accept().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut b = [0];
            client.read_exact(&mut b).unwrap();
            request.push(b[0]);
        }
        assert!(
            request
                .starts_with(format!("CONNECT target.invalid:{ssh_port} HTTP/1.1\r\n").as_bytes())
        );
        let upstream = TcpStream::connect(("127.0.0.1", ssh_port)).unwrap();
        client
            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .unwrap();
        client.set_read_timeout(None).unwrap();
        let mut client_in = client.try_clone().unwrap();
        let mut upstream_out = upstream.try_clone().unwrap();
        let forward = std::thread::spawn(move || {
            let _ = std::io::copy(&mut client_in, &mut upstream_out);
            let _ = upstream_out.shutdown(Shutdown::Write);
        });
        let mut upstream_in = upstream;
        let _ = std::io::copy(&mut upstream_in, &mut client);
        let _ = client.shutdown(Shutdown::Both);
        forward.join().unwrap();
    });
    let mut profile = ConnectionProfile::local_default();
    profile.id = "ssh-proxy-fixture".into();
    profile.transport = TransportKind::Ssh;
    profile.host = "target.invalid".into();
    profile.port = ssh_port;
    profile.username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
    profile.ssh_auth = SshAuthPreference::Agent;
    profile.proxy = ProxySpec::HttpConnect {
        host: "127.0.0.1".into(),
        port: proxy_port,
    };
    let open = |id, profile| {
        TerminalSessionHandle::spawn(
            id,
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap()
    };
    let first = open("proxy-first", profile.clone());
    let mut prompt = None;
    wait(|| {
        prompt = first.ssh_host_key_prompts().try_recv().ok();
        prompt.is_some()
    });
    let prompt = prompt.unwrap();
    assert_eq!(prompt.identity.host, "target.invalid");
    assert!(first.answer_ssh_prompt(prompt, true));
    wait(|| first.is_alive() || first.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(first.is_alive());
    let second = open("proxy-second", profile);
    wait(|| second.is_alive() || second.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(second.is_alive());
    assert!(second.ssh_host_key_prompts().try_recv().is_err());
    assert!(first.shared_ssh().is_some());
    second.send_raw(b"printf 'SSH_PROXY_%s\\n' OK\n");
    wait(|| contains(&second, "SSH_PROXY_OK"));
    first.shutdown();
    second.shutdown();
    server.join().unwrap();
}

#[test]
#[ignore = "requires disposable sshd and agent fixture"]
fn ssh_connects_and_reuses_authenticated_proxy() {
    use metroterm_session::{ProxySpec, SshAuthPreference};
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    if std::env::var_os("METROTERM_AUTH_PROXY_SSH_CHILD").is_none() {
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "ssh_connects_and_reuses_authenticated_proxy",
                "--ignored",
                "--nocapture",
            ])
            .env("METROTERM_AUTH_PROXY_SSH_CHILD", "1")
            .env("HOME", home.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let ssh_port: u16 = std::env::var("METROTERM_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut client, _) = listener.accept().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut b = [0];
            client.read_exact(&mut b).unwrap();
            request.push(b[0]);
        }
        assert!(
            request
                .starts_with(format!("CONNECT target.invalid:{ssh_port} HTTP/1.1\r\n").as_bytes())
        );
        assert!(
            request
                .windows(b"Proxy-Authorization: Basic dXNlcjpwYXNz\r\n".len())
                .any(|v| v == b"Proxy-Authorization: Basic dXNlcjpwYXNz\r\n")
        );
        let upstream = TcpStream::connect(("127.0.0.1", ssh_port)).unwrap();
        client
            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .unwrap();
        client.set_read_timeout(None).unwrap();
        let mut client_in = client.try_clone().unwrap();
        let mut upstream_out = upstream.try_clone().unwrap();
        let forward = std::thread::spawn(move || {
            let _ = std::io::copy(&mut client_in, &mut upstream_out);
            let _ = upstream_out.shutdown(Shutdown::Write);
        });
        let mut upstream_in = upstream;
        let _ = std::io::copy(&mut upstream_in, &mut client);
        let _ = client.shutdown(Shutdown::Both);
        forward.join().unwrap();
    });
    let mut profile = ConnectionProfile::local_default();
    profile.id = "ssh-proxy-fixture".into();
    profile.transport = TransportKind::Ssh;
    profile.host = "target.invalid".into();
    profile.port = ssh_port;
    profile.username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
    profile.ssh_auth = SshAuthPreference::Agent;
    profile.proxy = ProxySpec::HttpConnect {
        host: "127.0.0.1".into(),
        port: proxy_port,
    };
    profile.proxy_username = Some("user".into());
    let open = |id, profile| {
        TerminalSessionHandle::spawn(
            id,
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap()
    };
    let first = open("proxy-first", profile.clone());
    let mut proxy_prompt = None;
    wait(|| {
        proxy_prompt = first.ssh_password_prompts().try_recv().ok();
        proxy_prompt.is_some()
    });
    let proxy_prompt = proxy_prompt.unwrap();
    assert!(
        matches!(&proxy_prompt.kind, metroterm_session::SessionAuthPromptKind::ProxyPassword { username, .. } if username == "user")
    );
    assert!(first.answer_ssh_password(proxy_prompt, Some(zeroize::Zeroizing::new("pass".into()))));
    let mut prompt = None;
    wait(|| {
        prompt = first.ssh_host_key_prompts().try_recv().ok();
        prompt.is_some()
    });
    let prompt = prompt.unwrap();
    assert_eq!(prompt.identity.host, "target.invalid");
    assert!(first.answer_ssh_prompt(prompt, true));
    wait(|| first.is_alive() || first.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(first.is_alive());
    let second = open("proxy-second", profile);
    wait(|| second.is_alive() || second.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(second.is_alive());
    assert!(second.ssh_host_key_prompts().try_recv().is_err());
    assert!(second.ssh_password_prompts().try_recv().is_err());
    assert!(first.shared_ssh().is_some());
    second.send_raw(b"printf 'SSH_PROXY_%s\\n' OK\n");
    wait(|| contains(&second, "SSH_PROXY_OK"));
    first.shutdown();
    second.shutdown();
    server.join().unwrap();
}

#[test]
#[ignore = "requires disposable sshd and agent fixture"]
fn ssh_connects_using_stored_global_proxy() {
    use metroterm_session::{ProxySpec, SshAuthPreference};
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    // The stored-proxy path needs a Secret Service on a session bus; the
    // keyring harness (test-keyring-integration.sh) runs this test against its
    // own disposable bus, while a bare run has no credential store at all.
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        eprintln!("skipping stored global proxy test: no D-Bus session bus");
        return;
    }
    if std::env::var_os("METROTERM_STORED_PROXY_SSH_CHILD").is_none() {
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "ssh_connects_using_stored_global_proxy",
                "--ignored",
                "--nocapture",
            ])
            .env("METROTERM_STORED_PROXY_SSH_CHILD", "1")
            .env("HOME", home.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let ssh_port: u16 = std::env::var("METROTERM_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut client, _) = listener.accept().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut b = [0];
            client.read_exact(&mut b).unwrap();
            request.push(b[0]);
        }
        assert!(
            request
                .starts_with(format!("CONNECT target.invalid:{ssh_port} HTTP/1.1\r\n").as_bytes())
        );
        assert!(
            request
                .windows(b"Proxy-Authorization: Basic dXNlcjpwYXNz\r\n".len())
                .any(|v| v == b"Proxy-Authorization: Basic dXNlcjpwYXNz\r\n")
        );
        let upstream = TcpStream::connect(("127.0.0.1", ssh_port)).unwrap();
        client
            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .unwrap();
        client.set_read_timeout(None).unwrap();
        let mut client_in = client.try_clone().unwrap();
        let mut upstream_out = upstream.try_clone().unwrap();
        let forward = std::thread::spawn(move || {
            let _ = std::io::copy(&mut client_in, &mut upstream_out);
            let _ = upstream_out.shutdown(Shutdown::Write);
        });
        let mut upstream_in = upstream;
        let _ = std::io::copy(&mut upstream_in, &mut client);
        let _ = client.shutdown(Shutdown::Both);
        forward.join().unwrap();
    });
    let mut profile = ConnectionProfile::local_default();
    profile.id = "ssh-proxy-fixture".into();
    profile.transport = TransportKind::Ssh;
    profile.host = "target.invalid".into();
    profile.port = ssh_port;
    profile.username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
    profile.ssh_auth = SshAuthPreference::Agent;
    profile.proxy = ProxySpec::HttpConnect {
        host: "127.0.0.1".into(),
        port: proxy_port,
    };
    profile.proxy_username = Some("user".into());
    profile.use_global_proxy = true;
    let credential = metroterm_session::proxy::save_global_password(
        &profile.proxy,
        "user",
        zeroize::Zeroizing::new("pass".into()),
    )
    .unwrap();
    profile.global_proxy_credential_id = Some(credential.clone());
    let proxy_spec = profile.proxy.clone();
    let open = |id, profile| {
        TerminalSessionHandle::spawn(
            id,
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap()
    };
    let first = open("proxy-first", profile.clone());
    // The first SSH session must read the global credential without prompting.
    assert!(first.ssh_password_prompts().try_recv().is_err());
    let mut prompt = None;
    wait(|| {
        prompt = first.ssh_host_key_prompts().try_recv().ok();
        prompt.is_some()
    });
    let prompt = prompt.unwrap();
    assert_eq!(prompt.identity.host, "target.invalid");
    assert!(first.answer_ssh_prompt(prompt, true));
    wait(|| first.is_alive() || first.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(first.is_alive());
    let second = open("proxy-second", profile);
    wait(|| second.is_alive() || second.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(second.is_alive());
    assert!(second.ssh_host_key_prompts().try_recv().is_err());
    assert!(second.ssh_password_prompts().try_recv().is_err());
    assert!(first.shared_ssh().is_some());
    second.send_raw(b"printf 'SSH_PROXY_%s\\n' OK\n");
    wait(|| contains(&second, "SSH_PROXY_OK"));
    first.shutdown();
    second.shutdown();
    server.join().unwrap();
    metroterm_session::proxy::delete_global_password(&proxy_spec, "user", &credential).unwrap();
}

#[test]
#[ignore = "requires disposable sshd and agent fixture"]
fn two_jump_route_verifies_each_host_and_reuses_final_connection() {
    use metroterm_session::{SessionAuthPromptKind, SshAuthPreference, SshJump};
    use std::io;
    use std::net::{Shutdown, TcpListener, TcpStream};
    if std::env::var_os("METROTERM_JUMP_SSH_CHILD").is_none() {
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "two_jump_route_verifies_each_host_and_reuses_final_connection",
                "--ignored",
                "--nocapture",
            ])
            .env("METROTERM_JUMP_SSH_CHILD", "1")
            .env("HOME", home.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let ssh_port: u16 = std::env::var("METROTERM_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let user = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
    let mut servers = Vec::new();
    let mut ports = Vec::new();
    for _ in 0..2 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        ports.push(listener.local_addr().unwrap().port());
        servers.push(std::thread::spawn(move || {
            let (mut incoming, _) = listener.accept().unwrap();
            let mut upstream = TcpStream::connect(("127.0.0.1", ssh_port)).unwrap();
            let mut input = incoming.try_clone().unwrap();
            let mut output = upstream.try_clone().unwrap();
            let send = std::thread::spawn(move || {
                let _ = io::copy(&mut input, &mut output);
                let _ = output.shutdown(Shutdown::Write);
            });
            let _ = io::copy(&mut upstream, &mut incoming);
            let _ = incoming.shutdown(Shutdown::Both);
            send.join().unwrap();
        }));
    }
    let mut profile = ConnectionProfile::local_default();
    profile.id = "ssh-two-jumps".into();
    profile.transport = TransportKind::Ssh;
    profile.host = "127.0.0.1".into();
    profile.port = ports[1];
    profile.username = user.clone();
    profile.ssh_auth = SshAuthPreference::Agent;
    profile.ssh_jumps = vec![
        SshJump {
            host: "127.0.0.1".into(),
            port: ssh_port,
            username: user.clone(),
            auth: SshAuthPreference::Agent,
            identity_file: None,
            remember_password: false,
            from_profile: false,
        },
        SshJump {
            host: "127.0.0.1".into(),
            port: ports[0],
            username: user.clone(),
            auth: SshAuthPreference::PrivateKey,
            identity_file: None,
            remember_password: false,
            from_profile: false,
        },
    ];
    let open = |id, profile| {
        TerminalSessionHandle::spawn(
            id,
            profile,
            TerminalGridSize::default(),
            TerminalScheme::dark(),
            true,
        )
        .unwrap()
    };
    let first = open("jump-first", profile.clone());
    for (index, expected) in [ssh_port, ports[0], ports[1]].into_iter().enumerate() {
        let mut prompt = None;
        wait(|| {
            prompt = first.ssh_host_key_prompts().try_recv().ok();
            prompt.is_some() || first.runtime_state() == SessionRuntimeState::Disconnected
        });
        let prompt = prompt.expect("jump SSH disconnected before host key confirmation");
        assert_eq!(prompt.identity.port, expected);
        assert!(first.answer_ssh_prompt(prompt, true));
        if index == 1 {
            for (is_path, value) in [
                (true, std::env::var("METROTERM_TEST_SSH_KEY").unwrap()),
                (false, "test-passphrase".into()),
            ] {
                let mut question = None;
                wait(|| {
                    question = first.ssh_password_prompts().try_recv().ok();
                    question.is_some() || first.runtime_state() == SessionRuntimeState::Disconnected
                });
                let question = question.expect("jump authentication prompt missing");
                assert!(matches!(
                    (&question.kind, is_path),
                    (SessionAuthPromptKind::PrivateKeyPath, true)
                        | (SessionAuthPromptKind::PrivateKeyPassphrase, false)
                ));
                let endpoint = question.endpoint.as_ref().unwrap();
                assert_eq!(endpoint.port, ports[0]);
                assert_eq!(endpoint.username, user);
                assert!(first.answer_ssh_password(question, Some(zeroize::Zeroizing::new(value))));
            }
        }
    }
    wait(|| first.is_alive() || first.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(
        first.is_alive(),
        "jump chain failed: {:?}",
        first
            .snapshot()
            .rows
            .iter()
            .map(|r| r.text.as_ref())
            .collect::<Vec<_>>()
    );
    let second = open("jump-second", profile);
    wait(|| second.is_alive() || second.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(second.is_alive());
    assert!(second.ssh_host_key_prompts().try_recv().is_err());
    second.send_raw(b"printf 'TWO_JUMPS_%s\\n' OK\n");
    wait(|| contains(&second, "TWO_JUMPS_OK"));
    first.shutdown();
    second.shutdown();
    for server in servers {
        server.join().unwrap();
    }
}

#[test]
#[ignore = "requires disposable sshd and agent fixture"]
fn jump_rejection_and_cancellation_do_not_contact_target() {
    use metroterm_session::{SshAuthPreference, SshJump};
    use std::net::TcpListener;
    if std::env::var_os("METROTERM_JUMP_CANCEL_CHILD").is_none() {
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "jump_rejection_and_cancellation_do_not_contact_target",
                "--ignored",
                "--nocapture",
            ])
            .env("METROTERM_JUMP_CANCEL_CHILD", "1")
            .env("HOME", home.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::Ssh;
    profile.host = "127.0.0.1".into();
    profile.port = listener.local_addr().unwrap().port();
    profile.username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
    profile.ssh_jumps = vec![SshJump {
        host: "127.0.0.1".into(),
        port: std::env::var("METROTERM_TEST_SSH_PORT")
            .unwrap()
            .parse()
            .unwrap(),
        username: profile.username.clone(),
        auth: SshAuthPreference::Agent,
        identity_file: None,
        remember_password: false,
        from_profile: false,
    }];
    let session = TerminalSessionHandle::spawn(
        "jump-cancel",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let mut old = None;
    wait(|| {
        old = session.ssh_host_key_prompts().try_recv().ok();
        old.is_some()
    });
    session.disconnect();
    assert!(!session.answer_ssh_prompt(old.unwrap(), true));
    wait(|| session.runtime_state() == SessionRuntimeState::Disconnected);
    session.reconnect();
    let mut prompt = None;
    wait(|| {
        prompt = session.ssh_host_key_prompts().try_recv().ok();
        prompt.is_some()
    });
    assert!(session.answer_ssh_prompt(prompt.unwrap(), false));
    wait(|| session.runtime_state() == SessionRuntimeState::Disconnected);
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    session.shutdown();
}

#[test]
#[ignore = "requires disposable sshd and encrypted key fixture"]
fn configured_private_key_path_still_prompts_for_passphrase() {
    use metroterm_session::{SessionAuthPromptKind, SshAuthPreference};
    if std::env::var_os("METROTERM_KEY_PATH_CHILD").is_none() {
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "configured_private_key_path_still_prompts_for_passphrase",
                "--ignored",
                "--nocapture",
            ])
            .env("METROTERM_KEY_PATH_CHILD", "1")
            .env("HOME", home.path())
            .env_remove("SSH_AUTH_SOCK")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::Ssh;
    profile.host = "127.0.0.1".into();
    profile.port = std::env::var("METROTERM_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    profile.username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
    profile.ssh_auth = SshAuthPreference::Auto;
    profile.ssh_identity_file = Some(std::env::var("METROTERM_TEST_SSH_KEY").unwrap());
    let session = TerminalSessionHandle::spawn(
        "saved-key-path",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let mut host = None;
    wait(|| {
        host = session.ssh_host_key_prompts().try_recv().ok();
        host.is_some()
    });
    assert!(session.answer_ssh_prompt(host.unwrap(), true));
    let mut question = None;
    wait(|| {
        question = session.ssh_password_prompts().try_recv().ok();
        question.is_some()
    });
    let question = question.unwrap();
    assert!(matches!(
        question.kind,
        SessionAuthPromptKind::PrivateKeyPassphrase
    ));
    assert!(session.answer_ssh_password(
        question,
        Some(zeroize::Zeroizing::new("test-passphrase".into()))
    ));
    wait(|| session.is_alive() || session.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(session.is_alive());
    session.send_raw(b"printf 'SAVED_KEY_%s\\n' OK\n");
    wait(|| contains(&session, "SAVED_KEY_OK"));
    session.shutdown();
}

#[test]
#[ignore = "requires disposable sshd with SFTP and agent fixture"]
fn sftp_lists_real_directory_on_current_ssh_connection() {
    use metroterm_session::sftp::list_directory;
    if std::env::var_os("METROTERM_SFTP_TEST_CHILD").is_none() {
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "sftp_lists_real_directory_on_current_ssh_connection",
                "--ignored",
                "--nocapture",
            ])
            .env("METROTERM_SFTP_TEST_CHILD", "1")
            .env("HOME", home.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let fixture = tempfile::tempdir().unwrap();
    std::fs::create_dir(fixture.path().join("folder")).unwrap();
    std::fs::write(fixture.path().join("hello 世界.txt"), b"hello").unwrap();
    std::fs::write(fixture.path().join(".hidden"), b"x").unwrap();
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::Ssh;
    profile.host = "127.0.0.1".into();
    profile.port = std::env::var("METROTERM_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    profile.username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
    let session = TerminalSessionHandle::spawn(
        "sftp-test",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let prompt = session.ssh_host_key_prompts().recv_blocking().unwrap();
    assert!(session.answer_ssh_prompt(prompt, true));
    wait(|| session.is_alive() || session.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(session.is_alive());
    let lease = session.shared_ssh().expect("missing shared SSH lease");
    let result = list_directory(lease, fixture.path().to_string_lossy().into_owned())
        .recv_blocking()
        .unwrap()
        .unwrap();
    assert_eq!(result.path, fixture.path().to_str().unwrap());
    assert!(
        result
            .entries
            .iter()
            .any(|f| f.name == "folder" && f.directory)
    );
    assert!(
        result
            .entries
            .iter()
            .any(|f| f.name == "hello 世界.txt" && f.size == Some(5) && !f.directory)
    );
    assert!(result.entries.iter().any(|f| f.name == ".hidden"));
    let lease = session.shared_ssh().unwrap();
    let failure = list_directory(
        lease,
        format!("{}/no-such-folder", fixture.path().display()),
    )
    .recv_blocking()
    .unwrap();
    assert!(failure.is_err());
    let stale = session.shared_ssh().unwrap();
    session.disconnect();
    assert!(
        list_directory(stale, fixture.path().to_string_lossy().into_owned())
            .recv_blocking()
            .unwrap()
            .is_err()
    );
    session.shutdown();
}

#[test]
#[ignore = "requires disposable sshd with SFTP and agent fixture"]
fn sftp_batch_checks_conflicts_and_changes_only_selected_files() {
    use metroterm_session::sftp::batch::{RemoteBatchAction as Action, execute};
    if std::env::var_os("METROTERM_SFTP_BATCH_CHILD").is_none() {
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "sftp_batch_checks_conflicts_and_changes_only_selected_files",
                "--ignored",
                "--nocapture",
            ])
            .env("METROTERM_SFTP_BATCH_CHILD", "1")
            .env("HOME", home.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("src");
    let dst = root.path().join("dst");
    std::fs::create_dir(&src).unwrap();
    std::fs::create_dir(&dst).unwrap();
    std::fs::write(src.join("a"), b"alpha\0").unwrap();
    std::fs::write(src.join("b"), b"beta").unwrap();
    std::fs::write(dst.join("b"), b"existing").unwrap();
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::Ssh;
    profile.host = "127.0.0.1".into();
    profile.port = std::env::var("METROTERM_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    profile.username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
    let session = TerminalSessionHandle::spawn(
        "sftp-batch",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let prompt = session.ssh_host_key_prompts().recv_blocking().unwrap();
    assert!(session.answer_ssh_prompt(prompt, true));
    wait(|| session.is_alive() || session.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(session.is_alive());
    let dir = src.to_str().unwrap().to_owned();
    let target = dst.to_str().unwrap().to_owned();
    let run = |names: &[&str], action| {
        execute(
            session.shared_ssh().unwrap(),
            dir.clone(),
            {
                let listing = metroterm_session::sftp::list_directory(
                    session.shared_ssh().unwrap(),
                    dir.clone(),
                )
                .recv_blocking()
                .unwrap()
                .unwrap();
                names
                    .iter()
                    .map(|name| {
                        listing
                            .entries
                            .iter()
                            .find(|entry| entry.name == *name)
                            .cloned()
                            .unwrap_or(metroterm_session::sftp::RemoteEntry {
                                name: (*name).to_owned(),
                                directory: false,
                                symlink: false,
                                regular: false,
                                size: None,
                                mode: None,
                                modified: None,
                                uid: None,
                                gid: None,
                            })
                    })
                    .collect()
            },
            action,
        )
        .recv_blocking()
        .unwrap()
    };
    // Invalid wire bytes must never be turned into a different, valid filename.
    #[cfg(unix)]
    {
        use metroterm_session::sftp::transfer::{TransferRequest, start as transfer};
        use std::os::unix::{ffi::OsStrExt, fs::symlink};
        let replacement = "name-\u{fffd}";
        std::fs::write(src.join(replacement), b"valid replacement character").unwrap();
        assert_eq!(
            run(
                &[replacement],
                Action::Copy {
                    destination: target.clone()
                }
            )
            .unwrap()
            .completed,
            1
        );
        assert_eq!(
            std::fs::read(dst.join(replacement)).unwrap(),
            b"valid replacement character"
        );
        symlink(replacement, src.join("unicode-link")).unwrap();
        assert_eq!(
            run(
                &["unicode-link"],
                Action::Copy {
                    destination: target.clone()
                }
            )
            .unwrap()
            .completed,
            1
        );
        assert_eq!(
            std::fs::read_link(dst.join("unicode-link")).unwrap(),
            std::path::Path::new(replacement)
        );
        let invalid = std::ffi::OsStr::from_bytes(b"name-\xff");
        std::fs::write(src.join(invalid), b"invalid bytes").unwrap();
        let result =
            metroterm_session::sftp::list_directory(session.shared_ssh().unwrap(), dir.clone())
                .recv_blocking()
                .unwrap();
        assert!(result.unwrap_err().contains("non-UTF-8"));
        std::fs::remove_file(src.join(invalid)).unwrap();

        let tree = src.join("invalid-tree");
        std::fs::create_dir(&tree).unwrap();
        std::fs::write(tree.join(invalid), b"invalid bytes").unwrap();
        std::fs::write(tree.join(replacement), b"must not change").unwrap();
        let entry =
            metroterm_session::sftp::list_directory(session.shared_ssh().unwrap(), dir.clone())
                .recv_blocking()
                .unwrap()
                .unwrap()
                .entries
                .into_iter()
                .find(|e| e.name == "invalid-tree")
                .unwrap();
        for action in [
            Action::Copy {
                destination: target.clone(),
            },
            Action::Delete,
        ] {
            let err = execute(
                session.shared_ssh().unwrap(),
                dir.clone(),
                vec![entry.clone()],
                action,
            )
            .recv_blocking()
            .unwrap()
            .unwrap_err();
            assert!(err.contains("non-UTF-8"), "{err}");
        }
        assert!(!dst.join("invalid-tree").exists());
        assert_eq!(
            std::fs::read(tree.join(replacement)).unwrap(),
            b"must not change"
        );
        assert_eq!(std::fs::read(tree.join(invalid)).unwrap(), b"invalid bytes");
        let download_dir = root.path().join("invalid-download");
        std::fs::create_dir(&download_dir).unwrap();
        let result = transfer(
            session.shared_ssh().unwrap(),
            TransferRequest::DownloadDirectory {
                remote_directory: dir.clone(),
                remote_entry: entry,
                local_directory: download_dir.clone(),
            },
        )
        .received
        .recv_blocking()
        .unwrap();
        assert!(result.unwrap_err().contains("non-UTF-8"));
        assert!(!download_dir.join("invalid-tree").exists());

        let invalid_dir = root
            .path()
            .join(std::ffi::OsStr::from_bytes(b"bad-dir-\xff"));
        std::fs::create_dir(&invalid_dir).unwrap();
        symlink(&invalid_dir, root.path().join("bad-dir-link")).unwrap();
        let result = metroterm_session::sftp::list_directory(
            session.shared_ssh().unwrap(),
            root.path().join("bad-dir-link").to_str().unwrap().into(),
        )
        .recv_blocking()
        .unwrap();
        assert!(result.unwrap_err().contains("non-UTF-8"));
        let error = run(
            &["a"],
            Action::Copy {
                destination: root.path().join("bad-dir-link").to_str().unwrap().into(),
            },
        )
        .unwrap_err();
        assert!(error.contains("non-UTF-8"), "{error}");
        assert!(!invalid_dir.join("a").exists());
    }
    assert!(
        run(
            &["a", "b"],
            Action::Copy {
                destination: target.clone()
            }
        )
        .is_err()
    );
    assert!(!dst.join("a").exists());
    assert_eq!(std::fs::read(dst.join("b")).unwrap(), b"existing");
    std::fs::remove_file(dst.join("b")).unwrap();
    let result = run(
        &["a", "b"],
        Action::Copy {
            destination: target.clone(),
        },
    )
    .unwrap();
    assert_eq!(result.completed, 2, "{:?}", result.failures);
    assert!(result.failures.is_empty());
    assert_eq!(std::fs::read(dst.join("a")).unwrap(), b"alpha\0");
    let result = run(&["a", "b"], Action::Permissions { mode: 0o640 }).unwrap();
    assert_eq!(result.completed, 2, "{:?}", result.failures);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(src.join("a"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o640
        );
    }
    let result = run(&["a"], Action::Permissions { mode: 0 }).unwrap();
    assert_eq!(result.completed, 1, "{:?}", result.failures);
    let result = run(
        &["a"],
        Action::Copy {
            destination: root.path().to_str().unwrap().into(),
        },
    )
    .unwrap();
    assert_eq!(result.completed, 0);
    assert_eq!(result.failures.len(), 1);
    assert!(!root.path().join("a").exists());
    let result = run(&["a"], Action::Permissions { mode: 0o600 }).unwrap();
    assert_eq!(result.completed, 1, "{:?}", result.failures);
    assert_eq!(std::fs::read(src.join("a")).unwrap(), b"alpha\0");
    assert!(run(&["../bad"], Action::Delete).is_err());
    assert!(run(&["a"], Action::Permissions { mode: 0o1000 }).is_err());
    let stale_item =
        metroterm_session::sftp::list_directory(session.shared_ssh().unwrap(), dir.clone())
            .recv_blocking()
            .unwrap()
            .unwrap()
            .entries
            .into_iter()
            .find(|e| e.name == "a")
            .unwrap();
    std::fs::write(src.join("a"), b"changed size").unwrap();
    assert!(
        execute(
            session.shared_ssh().unwrap(),
            dir.clone(),
            vec![stale_item],
            Action::Delete
        )
        .recv_blocking()
        .unwrap()
        .is_err()
    );
    assert!(src.join("a").exists());
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        std::os::unix::fs::symlink(
            std::ffi::OsStr::from_bytes(b"bad-\xff"),
            src.join("bad-link"),
        )
        .unwrap();
        assert!(
            run(
                &["bad-link"],
                Action::Copy {
                    destination: target.clone()
                }
            )
            .is_err()
        );
        assert!(std::fs::symlink_metadata(dst.join("bad-link")).is_err());
        std::os::unix::fs::symlink(src.join("a"), src.join("link")).unwrap();
        assert!(run(&["link"], Action::Permissions { mode: 0o777 }).is_err());
        std::os::unix::fs::symlink("old-missing", dst.join("link")).unwrap();
        assert!(
            run(
                &["link"],
                Action::Copy {
                    destination: target.clone()
                }
            )
            .is_err()
        );
        assert_eq!(
            std::fs::read_link(dst.join("link")).unwrap(),
            std::path::Path::new("old-missing")
        );
        std::fs::remove_file(dst.join("link")).unwrap();
        let copied = run(
            &["link"],
            Action::Copy {
                destination: target.clone(),
            },
        )
        .unwrap();
        assert_eq!(copied.completed, 1, "{:?}", copied.failures);
        assert_eq!(std::fs::read_link(dst.join("link")).unwrap(), src.join("a"));
        assert_eq!(run(&["link"], Action::Delete).unwrap().completed, 1);
        assert!(src.join("a").exists());
    }
    std::fs::remove_file(dst.join("a")).unwrap();
    std::fs::remove_file(dst.join("b")).unwrap();
    let result = run(
        &["a", "b"],
        Action::Move {
            destination: target,
        },
    )
    .unwrap();
    assert_eq!(result.completed, 2, "{:?}", result.failures);
    assert!(!src.join("a").exists());
    // Exercise bounded streaming beyond the former 64 MiB cap.
    use std::io::{Read, Seek, SeekFrom, Write};
    let mut large = std::fs::File::create(src.join("large")).unwrap();
    large.set_len(65 * 1024 * 1024).unwrap();
    large.write_all(b"start").unwrap();
    large.seek(SeekFrom::End(-3)).unwrap();
    large.write_all(b"end").unwrap();
    drop(large);
    let result = run(
        &["large"],
        Action::Copy {
            destination: dst.to_str().unwrap().into(),
        },
    )
    .unwrap();
    assert_eq!(result.completed, 1, "{:?}", result.failures);
    assert_eq!(
        std::fs::metadata(dst.join("large")).unwrap().len(),
        65 * 1024 * 1024
    );
    use metroterm_session::sftp::transfer::{TransferRequest, start as transfer};
    std::fs::remove_file(dst.join("large")).unwrap();
    let destination = dst.to_str().unwrap().to_owned();
    let download_dir = root.path().join("downloads");
    std::fs::create_dir(&download_dir).unwrap();
    let upload = transfer(
        session.shared_ssh().unwrap(),
        TransferRequest::Upload {
            local_file: src.join("large"),
            remote_directory: destination.clone(),
        },
    );
    assert_eq!(
        upload.received.recv_blocking().unwrap().unwrap(),
        65 * 1024 * 1024
    );
    assert_eq!(upload.transferred(), 65 * 1024 * 1024);
    assert_eq!(upload.total(), Some(65 * 1024 * 1024));
    let collision = transfer(
        session.shared_ssh().unwrap(),
        TransferRequest::Upload {
            local_file: src.join("large"),
            remote_directory: destination.clone(),
        },
    );
    assert!(collision.received.recv_blocking().unwrap().is_err());
    assert_eq!(
        std::fs::metadata(dst.join("large")).unwrap().len(),
        65 * 1024 * 1024
    );
    let remote =
        metroterm_session::sftp::list_directory(session.shared_ssh().unwrap(), destination.clone())
            .recv_blocking()
            .unwrap()
            .unwrap()
            .entries
            .into_iter()
            .find(|e| e.name == "large")
            .unwrap();
    let download = transfer(
        session.shared_ssh().unwrap(),
        TransferRequest::Download {
            remote_directory: destination.clone(),
            remote_file: remote.clone(),
            local_directory: download_dir.clone(),
        },
    );
    assert_eq!(
        download.received.recv_blocking().unwrap().unwrap(),
        65 * 1024 * 1024
    );
    assert_eq!(download.transferred(), 65 * 1024 * 1024);
    assert_eq!(
        std::fs::metadata(download_dir.join("large")).unwrap().len(),
        65 * 1024 * 1024
    );
    let mut original = std::fs::File::open(src.join("large")).unwrap();
    let mut retrieved = std::fs::File::open(download_dir.join("large")).unwrap();
    let mut left = [0u8; 65536];
    let mut right = [0u8; 65536];
    loop {
        let n = original.read(&mut left).unwrap();
        let mut count = 0;
        while count < n {
            let read = retrieved.read(&mut right[count..n]).unwrap();
            assert!(read > 0);
            count += read;
        }
        assert_eq!(&left[..n], &right[..n]);
        if n == 0 {
            break;
        }
    }
    let conflict = transfer(
        session.shared_ssh().unwrap(),
        TransferRequest::Download {
            remote_directory: destination.clone(),
            remote_file: remote,
            local_directory: download_dir.clone(),
        },
    );
    assert!(conflict.received.recv_blocking().unwrap().is_err());
    assert_eq!(
        std::fs::metadata(download_dir.join("large")).unwrap().len(),
        65 * 1024 * 1024
    );
    let cancel_dir = root.path().join("cancel-target");
    std::fs::create_dir(&cancel_dir).unwrap();
    let cancelled = transfer(
        session.shared_ssh().unwrap(),
        TransferRequest::Upload {
            local_file: src.join("large"),
            remote_directory: cancel_dir.to_str().unwrap().into(),
        },
    );
    wait(|| cancelled.transferred() > 0);
    cancelled.cancel();
    let error = cancelled.received.recv_blocking().unwrap().unwrap_err();
    assert!(error.contains("cancel"), "{error}");
    assert!(cancelled.transferred() < 65 * 1024 * 1024);
    let cancel_tree = src.join("cancel-tree");
    std::fs::create_dir(&cancel_tree).unwrap();
    std::fs::hard_link(src.join("large"), cancel_tree.join("large-child")).unwrap();
    let tree_cancelled = transfer(
        session.shared_ssh().unwrap(),
        TransferRequest::UploadDirectory {
            local_directory: cancel_tree,
            remote_directory: cancel_dir.to_str().unwrap().into(),
        },
    );
    wait(|| tree_cancelled.transferred() > 0);
    tree_cancelled.cancel();
    let error = tree_cancelled
        .received
        .recv_blocking()
        .unwrap()
        .unwrap_err();
    assert!(error.contains("cancel"), "{error}");
    assert!(tree_cancelled.transferred() < 65 * 1024 * 1024);
    assert!(cancel_dir.join("cancel-tree").is_dir());
    std::fs::remove_file(src.join("large")).unwrap();
    std::fs::remove_file(dst.join("large")).unwrap();
    let local_tree = src.join("upload-tree");
    std::fs::create_dir(&local_tree).unwrap();
    std::fs::create_dir(local_tree.join("nested")).unwrap();
    std::fs::create_dir(local_tree.join("empty")).unwrap();
    std::fs::write(local_tree.join("nested/payload"), b"directory-data").unwrap();
    let tree_upload = transfer(
        session.shared_ssh().unwrap(),
        TransferRequest::UploadDirectory {
            local_directory: local_tree.clone(),
            remote_directory: destination.clone(),
        },
    );
    assert_eq!(tree_upload.received.recv_blocking().unwrap().unwrap(), 14);
    assert_eq!(tree_upload.total(), Some(14));
    assert_eq!(
        std::fs::read(dst.join("upload-tree/nested/payload")).unwrap(),
        b"directory-data"
    );
    assert!(dst.join("upload-tree/empty").is_dir());
    let conflict = transfer(
        session.shared_ssh().unwrap(),
        TransferRequest::UploadDirectory {
            local_directory: local_tree.clone(),
            remote_directory: destination.clone(),
        },
    );
    assert!(conflict.received.recv_blocking().unwrap().is_err());
    assert_eq!(
        std::fs::read(dst.join("upload-tree/nested/payload")).unwrap(),
        b"directory-data"
    );
    let tree_entry =
        metroterm_session::sftp::list_directory(session.shared_ssh().unwrap(), destination.clone())
            .recv_blocking()
            .unwrap()
            .unwrap()
            .entries
            .into_iter()
            .find(|e| e.name == "upload-tree")
            .unwrap();
    let tree_download = transfer(
        session.shared_ssh().unwrap(),
        TransferRequest::DownloadDirectory {
            remote_directory: destination.clone(),
            remote_entry: tree_entry.clone(),
            local_directory: download_dir.clone(),
        },
    );
    assert_eq!(tree_download.received.recv_blocking().unwrap().unwrap(), 14);
    assert_eq!(
        std::fs::read(download_dir.join("upload-tree/nested/payload")).unwrap(),
        b"directory-data"
    );
    assert!(download_dir.join("upload-tree/empty").is_dir());
    let conflict = transfer(
        session.shared_ssh().unwrap(),
        TransferRequest::DownloadDirectory {
            remote_directory: destination.clone(),
            remote_entry: tree_entry,
            local_directory: download_dir.clone(),
        },
    );
    assert!(conflict.received.recv_blocking().unwrap().is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("nested/payload", local_tree.join("link")).unwrap();
        let target2 = root.path().join("link-target");
        std::fs::create_dir(&target2).unwrap();
        let reject = transfer(
            session.shared_ssh().unwrap(),
            TransferRequest::UploadDirectory {
                local_directory: local_tree.clone(),
                remote_directory: target2.to_str().unwrap().into(),
            },
        );
        assert!(reject.received.recv_blocking().unwrap().is_err());
        assert!(!target2.join("upload-tree").exists());
        std::os::unix::fs::symlink("nested/payload", dst.join("upload-tree/link")).unwrap();
        let entry = metroterm_session::sftp::list_directory(
            session.shared_ssh().unwrap(),
            destination.clone(),
        )
        .recv_blocking()
        .unwrap()
        .unwrap()
        .entries
        .into_iter()
        .find(|e| e.name == "upload-tree")
        .unwrap();
        let reject = transfer(
            session.shared_ssh().unwrap(),
            TransferRequest::DownloadDirectory {
                remote_directory: destination.clone(),
                remote_entry: entry,
                local_directory: target2.clone(),
            },
        );
        assert!(reject.received.recv_blocking().unwrap().is_err());
        assert!(!target2.join("upload-tree").exists());
    }
    std::fs::create_dir(src.join("nonempty")).unwrap();
    std::fs::write(src.join("nonempty/keep"), b"safe").unwrap();
    std::fs::create_dir(src.join("nonempty/nested")).unwrap();
    std::fs::write(src.join("nonempty/nested/data"), b"nested").unwrap();
    let result = run(
        &["nonempty"],
        Action::Copy {
            destination: dst.to_str().unwrap().into(),
        },
    )
    .unwrap();
    assert_eq!(result.completed, 1, "{:?}", result.failures);
    assert_eq!(
        std::fs::read(dst.join("nonempty/nested/data")).unwrap(),
        b"nested"
    );
    let result = run(&["nonempty"], Action::Permissions { mode: 0o750 }).unwrap();
    assert_eq!(result.completed, 1, "{:?}", result.failures);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        assert_eq!(
            std::fs::metadata(src.join("nonempty"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o750
        );
        symlink(dst.join("nonempty"), src.join("nonempty/link")).unwrap();
        symlink("missing-target", src.join("nonempty/nested/dangling")).unwrap();
        symlink("nonempty/nested/data", src.join("standalone-link")).unwrap();
        let result = run(
            &["nonempty", "standalone-link"],
            Action::Copy {
                destination: root.path().to_str().unwrap().into(),
            },
        )
        .unwrap();
        assert_eq!(result.completed, 2, "{:?}", result.failures);
        assert_eq!(
            std::fs::read_link(root.path().join("nonempty/link")).unwrap(),
            dst.join("nonempty")
        );
        assert_eq!(
            std::fs::read_link(root.path().join("nonempty/nested/dangling")).unwrap(),
            std::path::Path::new("missing-target")
        );
        assert_eq!(
            std::fs::read_link(root.path().join("standalone-link")).unwrap(),
            std::path::Path::new("nonempty/nested/data")
        );
        assert!(
            run(
                &["standalone-link"],
                Action::Copy {
                    destination: root.path().to_str().unwrap().into()
                }
            )
            .is_err()
        );
        assert!(!std::fs::read_dir(root.path()).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".metroterm-link-probe-")
        }));
    }
    let result = run(&["nonempty"], Action::Delete).unwrap();
    assert_eq!(result.completed, 1, "{:?}", result.failures);
    assert!(!src.join("nonempty").exists());
    assert!(dst.join("nonempty/nested/data").exists());
    let disconnect_path = dst.join("disconnect-large");
    let disconnect_file = std::fs::File::create(&disconnect_path).unwrap();
    disconnect_file.set_len(65 * 1024 * 1024).unwrap();
    drop(disconnect_file);
    let entry =
        metroterm_session::sftp::list_directory(session.shared_ssh().unwrap(), destination.clone())
            .recv_blocking()
            .unwrap()
            .unwrap()
            .entries
            .into_iter()
            .find(|e| e.name == "disconnect-large")
            .unwrap();
    let interrupted = transfer(
        session.shared_ssh().unwrap(),
        TransferRequest::Download {
            remote_directory: destination.clone(),
            remote_file: entry,
            local_directory: download_dir.clone(),
        },
    );
    wait(|| interrupted.transferred() > 0);
    let stale = session.shared_ssh().unwrap();
    let transfer_stale = stale.clone();
    session.disconnect();
    assert!(interrupted.received.recv_blocking().unwrap().is_err());
    assert!(interrupted.transferred() < 65 * 1024 * 1024);
    let attempt = transfer(
        transfer_stale,
        TransferRequest::Upload {
            local_file: dst.join("a"),
            remote_directory: dir.clone(),
        },
    );
    assert!(attempt.received.recv_blocking().unwrap().is_err());
    assert!(!src.join("a").exists());
    assert!(
        execute(
            stale,
            dir,
            vec![metroterm_session::sftp::RemoteEntry {
                name: "nonempty".into(),
                directory: true,
                symlink: false,
                regular: false,
                size: None,
                mode: None,
                modified: None,
                uid: None,
                gid: None
            }],
            Action::Delete
        )
        .recv_blocking()
        .unwrap()
        .is_err()
    );
    session.shutdown();
}

#[test]
#[ignore = "requires disposable sshd and agent fixture"]
fn ssh_local_and_dynamic_tunnels_forward_and_stop() {
    use metroterm_session::tunnel::{LocalKind, start_local, start_remote, start_remote_to};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    if std::env::var_os("METROTERM_TUNNEL_TEST_CHILD").is_none() {
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "ssh_local_and_dynamic_tunnels_forward_and_stop",
                "--ignored",
                "--nocapture",
            ])
            .env("METROTERM_TUNNEL_TEST_CHILD", "1")
            .env("HOME", home.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::Ssh;
    profile.host = "127.0.0.1".into();
    profile.port = std::env::var("METROTERM_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    profile.username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
    let session = TerminalSessionHandle::spawn(
        "tunnel-test",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let prompt = session.ssh_host_key_prompts().recv_blocking().unwrap();
    assert!(session.answer_ssh_prompt(prompt, true));
    wait(|| session.is_alive() || session.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(session.is_alive());
    let lease = session.shared_ssh().unwrap();
    let bind = "127.0.0.1:0".parse().unwrap();
    let unsafe_bind = start_local(
        lease.clone(),
        "0.0.0.0:0".parse().unwrap(),
        LocalKind::Dynamic,
    );
    assert!(
        unsafe_bind
            .ready
            .recv_blocking()
            .unwrap()
            .unwrap_err()
            .contains("loopback")
    );
    let echo = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = echo.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        for _ in 0..4 {
            let (mut stream, _) = echo.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut data = [0; 5];
            stream.read_exact(&mut data).unwrap();
            stream.write_all(&data).unwrap();
        }
    });
    let fixed = start_local(
        lease.clone(),
        bind,
        LocalKind::Fixed {
            host: "127.0.0.1".into(),
            port,
        },
    );
    let fixed_addr = fixed.ready.recv_blocking().unwrap().unwrap();
    let mut stream = TcpStream::connect(fixed_addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(b"FIXED").unwrap();
    let mut response = [0; 5];
    stream.read_exact(&mut response).unwrap();
    assert_eq!(&response, b"FIXED");
    drop(stream);
    wait(|| fixed.stats().sent == 5 && fixed.stats().received == 5);
    fixed.stop();
    assert!(fixed.finished.recv_blocking().unwrap().is_ok());
    assert!(TcpStream::connect(fixed_addr).is_err());
    let dynamic = start_local(lease.clone(), bind, LocalKind::Dynamic);
    let dynamic_addr = dynamic.ready.recv_blocking().unwrap().unwrap();
    for version in 0..3 {
        let mut stream = TcpStream::connect(dynamic_addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let port_bytes = port.to_be_bytes();
        match version {
            0 => {
                // SOCKS4 IPv4
                stream
                    .write_all(&[4, 1, port_bytes[0], port_bytes[1], 127, 0, 0, 1, 0])
                    .unwrap();
                let mut reply = [0; 8];
                stream.read_exact(&mut reply).unwrap();
                assert_eq!(reply[1], 90);
            }
            1 => {
                // SOCKS4a remote DNS
                stream
                    .write_all(&[4, 1, port_bytes[0], port_bytes[1], 0, 0, 0, 1, 0])
                    .unwrap();
                stream.write_all(b"localhost\0").unwrap();
                let mut reply = [0; 8];
                stream.read_exact(&mut reply).unwrap();
                assert_eq!(reply[1], 90);
            }
            _ => {
                // SOCKS5 domain
                stream.write_all(&[5, 1, 0]).unwrap();
                let mut method = [0; 2];
                stream.read_exact(&mut method).unwrap();
                assert_eq!(method, [5, 0]);
                stream.write_all(&[5, 1, 0, 3, 9]).unwrap();
                stream.write_all(b"localhost").unwrap();
                stream.write_all(&port_bytes).unwrap();
                let mut reply = [0; 10];
                stream.read_exact(&mut reply).unwrap();
                assert_eq!(reply[1], 0);
            }
        }
        stream.write_all(b"PROXY").unwrap();
        stream.read_exact(&mut response).unwrap();
        assert_eq!(&response, b"PROXY");
    }
    server.join().unwrap();
    wait(|| dynamic.stats().sent == 15 && dynamic.stats().received == 15);
    let mut bad = TcpStream::connect(dynamic_addr).unwrap();
    bad.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    bad.write_all(&[5, 1, 2]).unwrap();
    let mut method = [0; 2];
    bad.read_exact(&mut method).unwrap();
    assert_eq!(method, [5, 255]);
    wait(|| dynamic.stats().failed == 1);
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let closed_port = closed.local_addr().unwrap().port().to_be_bytes();
    drop(closed);
    let mut denied = TcpStream::connect(dynamic_addr).unwrap();
    denied
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    denied.write_all(&[5, 1, 0]).unwrap();
    denied.read_exact(&mut method).unwrap();
    assert_eq!(method, [5, 0]);
    denied
        .write_all(&[5, 1, 0, 1, 127, 0, 0, 1, closed_port[0], closed_port[1]])
        .unwrap();
    let mut reply = [0; 10];
    denied.read_exact(&mut reply).unwrap();
    assert_ne!(reply[1], 0);
    wait(|| dynamic.stats().failed == 2);
    assert!(dynamic.last_error().is_some());
    let target = TcpListener::bind("127.0.0.1:0").unwrap();
    let target_addr = target.local_addr().unwrap();
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let remote_addr = probe.local_addr().unwrap();
    // A real server-side bind conflict must be reported without poisoning the port.
    let occupied = start_remote(lease.clone(), remote_addr.port(), target_addr);
    assert!(occupied.ready.recv_blocking().unwrap().is_err());
    assert!(occupied.finished.recv_blocking().unwrap().is_err());
    drop(probe);
    let target_thread = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut connection, _) = target.accept().unwrap();
            connection
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut data = [0; 6];
            connection.read_exact(&mut data).unwrap();
            connection.write_all(&data).unwrap();
        }
    });
    let bad_remote = start_remote(
        lease.clone(),
        remote_addr.port(),
        "127.0.0.1:0".parse().unwrap(),
    );
    assert!(bad_remote.ready.recv_blocking().unwrap().is_err());
    for _ in 0..2 {
        let remote = start_remote_to(
            lease.clone(),
            remote_addr.port(),
            "localhost".into(),
            target_addr.port(),
        );
        assert_eq!(remote.ready.recv_blocking().unwrap().unwrap(), remote_addr);
        let duplicate = start_remote(lease.clone(), remote_addr.port(), target_addr);
        assert!(duplicate.ready.recv_blocking().unwrap().is_err());
        let mut stream = TcpStream::connect(remote_addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(b"REMOTE").unwrap();
        let mut data = [0; 6];
        stream.read_exact(&mut data).unwrap();
        assert_eq!(&data, b"REMOTE");
        drop(stream);
        wait(|| remote.stats().sent == 6 && remote.stats().received == 6);
        remote.stop();
        assert!(remote.finished.recv_blocking().unwrap().is_ok());
        assert!(TcpStream::connect(remote_addr).is_err());
    }
    target_thread.join().unwrap();
    let mut idle = TcpStream::connect(dynamic_addr).unwrap();
    idle.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    wait(|| dynamic.stats().accepted >= 6 && dynamic.stats().active >= 1);
    session.disconnect();
    let result = dynamic.finished.recv_blocking().unwrap();
    assert!(result.is_err());
    assert!(TcpStream::connect(dynamic_addr).is_err());
    assert_eq!(idle.read(&mut [0; 1]).unwrap(), 0);
    let stale = start_local(lease, bind, LocalKind::Dynamic);
    assert!(stale.ready.recv_blocking().unwrap().is_err());
    session.shutdown();
}

#[test]
#[ignore = "requires disposable sshd and agent fixture"]
fn remote_monitor_samples_real_ssh_and_rejects_expired_lease() {
    if std::env::var_os("METROTERM_MONITOR_TEST_CHILD").is_none() {
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "remote_monitor_samples_real_ssh_and_rejects_expired_lease",
                "--ignored",
                "--nocapture",
            ])
            .env("METROTERM_MONITOR_TEST_CHILD", "1")
            .env("HOME", home.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::Ssh;
    profile.host = "127.0.0.1".into();
    profile.port = std::env::var("METROTERM_TEST_SSH_PORT")
        .unwrap()
        .parse()
        .unwrap();
    profile.username = std::env::var("METROTERM_TEST_SSH_USER").unwrap();
    let session = TerminalSessionHandle::spawn(
        "monitor-test",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let prompt = session.ssh_host_key_prompts().recv_blocking().unwrap();
    assert!(session.answer_ssh_prompt(prompt, true));
    wait(|| session.is_alive() || session.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(session.is_alive());
    let mut child = std::process::Command::new("/bin/sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let lease = session.shared_ssh().unwrap();
    let req = metroterm_session::monitor::sample(lease.clone());
    let text = req.result.recv_blocking().unwrap().unwrap();
    let mut sampler = metroterm_monitor::remote::RemoteMonitorSampler::default();
    sampler.ingest(&text).unwrap();
    assert!(sampler.latest.mem_total_bytes > 0 && sampler.latest.process_count > 0);
    assert!(
        sampler
            .latest
            .top_processes
            .iter()
            .any(|p| p.pid == std::process::id())
    );
    let entry = sampler
        .latest
        .top_processes
        .iter()
        .find(|p| p.pid == child.id())
        .expect("child missing from sample");
    let pid = entry.pid;
    let start = entry.start_ticks;
    let invoke = |start, action| {
        metroterm_session::monitor::process_action(lease.clone(), pid, start, action)
            .result
            .recv_blocking()
            .unwrap()
    };
    use metroterm_session::monitor::RemoteProcessAction as Action;
    assert!(invoke(start + 1, Action::Kill).is_err());
    assert!(child.try_wait().unwrap().is_none());
    let cmd = invoke(start, Action::CopyCommand).unwrap();
    assert!(cmd.contains("sleep") && cmd.contains("30"));
    assert!(invoke(start, Action::Kill).is_ok());
    assert!(!child.wait().unwrap().success());
    let req = metroterm_session::monitor::sample(lease.clone());
    req.cancel();
    assert!(req.result.recv_blocking().unwrap().is_err());
    let mut second = std::process::Command::new("/bin/sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let text = metroterm_session::monitor::sample(lease.clone())
        .result
        .recv_blocking()
        .unwrap()
        .unwrap();
    sampler.ingest(&text).unwrap();
    let entry = sampler
        .latest
        .top_processes
        .iter()
        .find(|p| p.pid == second.id())
        .unwrap();
    let second_pid = entry.pid;
    let second_start = entry.start_ticks;
    assert!(
        metroterm_session::monitor::process_action(
            lease.clone(),
            second_pid,
            second_start,
            Action::Terminate
        )
        .result
        .recv_blocking()
        .unwrap()
        .is_ok()
    );
    assert!(!second.wait().unwrap().success());
    session.disconnect();
    assert!(
        metroterm_session::monitor::process_action(
            lease.clone(),
            std::process::id(),
            1,
            Action::Kill
        )
        .result
        .recv_blocking()
        .unwrap()
        .is_err()
    );
    assert!(
        metroterm_session::monitor::sample(lease)
            .result
            .recv_blocking()
            .unwrap()
            .is_err()
    );
    session.shutdown();
}
