//! A controlled SSH server exercises password and multi-round OTP exchanges.
use metroterm_session::ssh::{HostKeyPrompt, SshConnection};
use russh::{Channel, ChannelId, Pty, server};
use std::sync::Arc;
use std::time::Duration;

struct TestServer {
    round: usize,
}
impl server::Handler for TestServer {
    type Error = russh::Error;
    async fn auth_password(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<server::Auth, Self::Error> {
        if user == "mfa" && password == "fixture-password" {
            self.round = 10;
            return Ok(server::Auth::Reject {
                proceed_with_methods: Some((&[russh::MethodKind::KeyboardInteractive][..]).into()),
                partial_success: true,
            });
        }
        let accepted = user == "test" && password == "fixture-password";
        if let Ok(path) = std::env::var("METROTERM_GUI_AUTH_RESULT") {
            use std::io::Write;
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                let _ = writeln!(file, "{}", if accepted { "accepted" } else { "rejected" });
            }
        }
        Ok(if accepted {
            server::Auth::Accept
        } else {
            server::Auth::reject()
        })
    }
    async fn auth_publickey(
        &mut self,
        user: &str,
        _key: server::VerifiedPublicKey<'_>,
    ) -> Result<server::Auth, Self::Error> {
        if user == "mfa-key" && self.round == 0 {
            self.round = 10;
            return Ok(server::Auth::Reject {
                proceed_with_methods: Some((&[russh::MethodKind::KeyboardInteractive][..]).into()),
                partial_success: true,
            });
        }
        // Sending another public key after the first factor is accepted is a
        // protocol regression; make the connection unable to finish.
        if user == "mfa-key" {
            self.round = 99;
        }
        Ok(server::Auth::reject())
    }
    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        user: &str,
        _: &str,
        response: Option<server::Response<'a>>,
    ) -> Result<server::Auth, Self::Error> {
        if user == "mfa" || user == "mfa-key" {
            return match (self.round, response.and_then(|mut r| r.next()).as_deref()) {
                (10, None) => Ok(server::Auth::Partial {
                    name: "Second factor".into(),
                    instructions: "Enter code".into(),
                    prompts: vec![("Code: ".into(), false)].into(),
                }),
                (10, Some(b"123456")) => Ok(server::Auth::Accept),
                _ => Ok(server::Auth::Reject {
                    proceed_with_methods: Some(
                        (&[russh::MethodKind::KeyboardInteractive][..]).into(),
                    ),
                    partial_success: false,
                }),
            };
        }
        if user == "multi" {
            return match response {
                None => Ok(server::Auth::Partial {
                    name: "Multiple questions".into(),
                    instructions: "Reply to both".into(),
                    prompts: vec![("First: ".into(), true), ("Second: ".into(), false)].into(),
                }),
                Some(mut values) => {
                    let first = values.next();
                    let second = values.next();
                    Ok(
                        if first.as_deref() == Some(b"alpha") && second.as_deref() == Some(b"beta")
                        {
                            server::Auth::Accept
                        } else {
                            server::Auth::reject()
                        },
                    )
                }
            };
        }
        if user != "test" {
            return Ok(server::Auth::reject());
        }
        let response = response.and_then(|mut r| r.next());
        match (self.round, response.as_deref()) {
            (0, None) => {
                self.round = 1;
                Ok(server::Auth::Partial {
                    name: "Step 1".into(),
                    instructions: "First factor".into(),
                    prompts: vec![("Password: ".into(), false)].into(),
                })
            }
            (1, Some(b"fixture-password")) => {
                self.round = 2;
                Ok(server::Auth::Partial {
                    name: "Step 2".into(),
                    instructions: "One-time code".into(),
                    prompts: vec![("OTP: ".into(), false)].into(),
                })
            }
            (2, Some(b"123456")) => Ok(server::Auth::Accept),
            _ => {
                self.round = 0;
                Ok(server::Auth::reject())
            }
        }
    }
    async fn channel_open_session(
        &mut self,
        _: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _: &str,
        _: u32,
        _: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        session.data(channel, &b"EARLY_PTY"[..])?;
        session.channel_success(channel)?;
        Ok(())
    }
    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        session.data(channel, &b"EARLY_SHELL"[..])?;
        session.channel_success(channel)?;
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires generated fixture host key"]
async fn password_retry_multiround_otp_and_early_channel_data() {
    let host_key =
        russh::keys::load_secret_key(std::env::var("METROTERM_TEST_HOST_PRIVATE").unwrap(), None)
            .unwrap();
    let config = Arc::new(server::Config {
        keys: vec![host_key],
        auth_rejection_time: Duration::ZERO,
        ..Default::default()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server_task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let config = config.clone();
            tokio::spawn(async move {
                if let Ok(session) =
                    server::run_stream(config, stream, TestServer { round: 0 }).await
                {
                    let _ = session.await;
                }
            });
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("known");
    let (tx, rx) = async_channel::bounded::<HostKeyPrompt>(4);
    let connect = tokio::spawn({
        let store = store.clone();
        let tx = tx.clone();
        async move { SshConnection::connect("127.0.0.1", port, store, tx).await }
    });
    rx.recv()
        .await
        .unwrap()
        .answer
        .send(metroterm_session::HostKeyDecision::AcceptAndSave)
        .await
        .unwrap();
    let mut client = connect.await.unwrap().unwrap();
    assert!(!client.password("test", "wrong".into()).await.unwrap());
    assert!(
        client
            .password("test", "fixture-password".into())
            .await
            .unwrap()
    );
    let mut pty = client.open_pty(80, 24, 800, 480).await.unwrap();
    let mut early = Vec::new();
    for _ in 0..2 {
        if let Some(russh::ChannelMsg::Data { data }) = pty.wait().await {
            early.extend_from_slice(&data);
        }
    }
    assert_eq!(early, b"EARLY_PTYEARLY_SHELL");
    pty.close().await.unwrap();
    client.disconnect().await.unwrap();
    let mut mfa = SshConnection::connect("127.0.0.1", port, store.clone(), tx.clone())
        .await
        .unwrap();
    let partial = mfa
        .password_result("mfa", "fixture-password".into())
        .await
        .unwrap();
    assert!(
        matches!(partial, russh::client::AuthResult::Failure { partial_success: true, ref remaining_methods } if remaining_methods.contains(&russh::MethodKind::KeyboardInteractive))
    );
    assert!(mfa.open_pty(80, 24, 800, 480).await.is_err());
    assert!(matches!(
        mfa.keyboard_start("mfa").await.unwrap(),
        russh::client::KeyboardInteractiveAuthResponse::InfoRequest { .. }
    ));
    assert!(matches!(
        mfa.keyboard_respond(vec!["123456".into()]).await.unwrap(),
        russh::client::KeyboardInteractiveAuthResponse::Success
    ));
    mfa.disconnect().await.unwrap();
    let mut key_mfa = SshConnection::connect("127.0.0.1", port, store.clone(), tx.clone())
        .await
        .unwrap();
    let result = key_mfa
        .private_key_result(
            "mfa-key",
            std::path::Path::new(&std::env::var("METROTERM_TEST_SSH_KEY").unwrap()),
            Some("test-passphrase"),
        )
        .await
        .unwrap();
    assert!(matches!(
        result,
        russh::client::AuthResult::Failure {
            partial_success: true,
            ..
        }
    ));
    assert!(key_mfa.open_pty(80, 24, 800, 480).await.is_err());
    assert!(matches!(
        key_mfa.keyboard_start("mfa-key").await.unwrap(),
        russh::client::KeyboardInteractiveAuthResponse::InfoRequest { .. }
    ));
    assert!(matches!(
        key_mfa
            .keyboard_respond(vec!["123456".into()])
            .await
            .unwrap(),
        russh::client::KeyboardInteractiveAuthResponse::Success
    ));
    key_mfa.disconnect().await.unwrap();
    let mut agent_mfa = SshConnection::connect("127.0.0.1", port, store.clone(), tx.clone())
        .await
        .unwrap();
    let result = agent_mfa.agent_result("mfa-key").await.unwrap().unwrap();
    assert!(matches!(
        result,
        russh::client::AuthResult::Failure {
            partial_success: true,
            ..
        }
    ));
    assert!(agent_mfa.open_pty(80, 24, 800, 480).await.is_err());
    assert!(matches!(
        agent_mfa.keyboard_start("mfa-key").await.unwrap(),
        russh::client::KeyboardInteractiveAuthResponse::InfoRequest { .. }
    ));
    assert!(matches!(
        agent_mfa
            .keyboard_respond(vec!["123456".into()])
            .await
            .unwrap(),
        russh::client::KeyboardInteractiveAuthResponse::Success
    ));
    agent_mfa.disconnect().await.unwrap();
    let mut otp = SshConnection::connect("127.0.0.1", port, store, tx)
        .await
        .unwrap();
    let first = otp.keyboard_start("test").await.unwrap();
    match first {
        russh::client::KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
            assert_eq!(prompts.len(), 1);
            assert!(!prompts[0].echo);
        }
        _ => panic!("expected first challenge"),
    }
    let second = otp
        .keyboard_respond(vec!["fixture-password".into()])
        .await
        .unwrap();
    match second {
        russh::client::KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
            assert_eq!(prompts.len(), 1);
            assert!(!prompts[0].echo);
        }
        _ => panic!("expected OTP challenge"),
    }
    assert!(matches!(
        otp.keyboard_respond(vec!["123456".into()]).await.unwrap(),
        russh::client::KeyboardInteractiveAuthResponse::Success
    ));
    let mut otp_pty = otp.open_pty(80, 24, 800, 480).await.unwrap();
    assert!(matches!(
        otp_pty.wait().await,
        Some(russh::ChannelMsg::Data { .. })
    ));
    otp_pty.close().await.unwrap();
    otp.disconnect().await.unwrap();
    // Exercise the same exchange through the desktop session worker in a
    // subprocess with an isolated HOME and no real SSH agent.
    let home = tempfile::tempdir().unwrap();
    let executable = std::env::current_exe().unwrap();
    let path = home.path().to_owned();
    let status = tokio::task::spawn_blocking(move || {
        let mut command = std::process::Command::new(executable);
        command
            .args([
                "--exact",
                "desktop_password_session_child",
                "--ignored",
                "--nocapture",
            ])
            .env("METROTERM_PASSWORD_CHILD_PORT", port.to_string())
            .env("HOME", path)
            .env_remove("SSH_AUTH_SOCK");
        if std::env::var("METROTERM_CRED_TEST").as_deref() == Ok("unavailable") {
            command.env_remove("DBUS_SESSION_BUS_ADDRESS");
        }
        command.status().unwrap()
    })
    .await
    .unwrap();
    assert!(status.success());
    let home = tempfile::tempdir().unwrap();
    let executable = std::env::current_exe().unwrap();
    let status = tokio::task::spawn_blocking(move || {
        std::process::Command::new(executable)
            .args(["--exact", "desktop_mfa_child", "--ignored", "--nocapture"])
            .env("METROTERM_MFA_PORT", port.to_string())
            .env("HOME", home.path())
            .env_remove("SSH_AUTH_SOCK")
            .status()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(status.success());
    for mode in [
        "key",
        "agent",
        "preset-key",
        "preset-agent",
        "preset-password",
        "missing-agent",
        "preset-keyboard",
    ] {
        let home = tempfile::tempdir().unwrap();
        let executable = std::env::current_exe().unwrap();
        let status = tokio::task::spawn_blocking(move || {
            let mut cmd = std::process::Command::new(executable);
            cmd.args([
                "--exact",
                "desktop_mfa_key_child",
                "--ignored",
                "--nocapture",
            ])
            .env("METROTERM_MFA_PORT", port.to_string())
            .env("METROTERM_MFA_KEY_MODE", mode)
            .env("HOME", home.path());
            if matches!(mode, "key" | "missing-agent") {
                cmd.env_remove("SSH_AUTH_SOCK");
            }
            cmd.status().unwrap()
        })
        .await
        .unwrap();
        assert!(status.success(), "{mode} MFA failed");
    }
    server_task.abort();
}

#[test]
#[ignore = "spawned by controlled SSH server integration"]
fn desktop_password_session_child() {
    use metroterm_session::{
        ConnectionProfile, CredentialNotice, SessionAuthPromptKind, SessionRuntimeState,
        TerminalSessionHandle, TransportKind,
    };
    use metroterm_theme::TerminalScheme;
    use metroterm_vt::TerminalGridSize;
    use std::time::Instant;
    use zeroize::Zeroizing;
    let Ok(port) = std::env::var("METROTERM_PASSWORD_CHILD_PORT") else {
        return;
    };
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::Ssh;
    profile.host = "127.0.0.1".into();
    profile.port = port.parse().unwrap();
    profile.username = "test".into();
    let session = TerminalSessionHandle::spawn(
        "password",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let wait = |condition: &mut dyn FnMut() -> bool| {
        while !condition() {
            assert!(Instant::now() < deadline, "timeout");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let mut key = None;
    wait(&mut || {
        key = session.ssh_host_key_prompts().try_recv().ok();
        key.is_some()
    });
    assert!(session.answer_ssh_prompt(key.unwrap(), true));
    let mut password = None;
    wait(&mut || {
        password = session.ssh_password_prompts().try_recv().ok();
        password.is_some()
    });
    if std::env::var("METROTERM_CRED_TEST").as_deref() == Ok("unavailable") {
        assert!(session.use_stored_ssh_password(password.take().unwrap()));
        wait(&mut || {
            password = session.ssh_password_prompts().try_recv().ok();
            password.is_some()
        });
        assert_eq!(
            password.as_ref().unwrap().notice,
            Some(CredentialNotice::Unavailable)
        );
        assert!(session.answer_ssh_password_and_remember(
            password.take().unwrap(),
            Zeroizing::new("fixture-password".into())
        ));
        wait(&mut || {
            session.is_alive() || session.runtime_state() == SessionRuntimeState::Disconnected
        });
        assert!(session.is_alive());
        wait(&mut || {
            session
                .snapshot()
                .rows
                .iter()
                .any(|row| row.text.contains("Could not confirm password"))
        });
        assert!(
            !std::path::Path::new(&std::env::var("HOME").unwrap())
                .join(".local/share/keyrings")
                .exists()
        );
        session.shutdown();
        return;
    }
    if std::env::var("METROTERM_CRED_TEST").as_deref() == Ok("1") {
        assert!(session.use_stored_ssh_password(password.take().unwrap()));
        wait(&mut || {
            password = session.ssh_password_prompts().try_recv().ok();
            password.is_some()
        });
        assert_eq!(
            password.as_ref().unwrap().notice,
            Some(CredentialNotice::NotFound)
        );
        assert!(session.answer_ssh_password_and_remember(
            password.take().unwrap(),
            Zeroizing::new("wrong".into())
        ));
        wait(&mut || {
            password = session.ssh_password_prompts().try_recv().ok();
            password.is_some()
        });
        assert!(session.use_stored_ssh_password(password.take().unwrap()));
        wait(&mut || {
            password = session.ssh_password_prompts().try_recv().ok();
            password.is_some()
        });
        assert_eq!(
            password.as_ref().unwrap().notice,
            Some(CredentialNotice::NotFound)
        );
        assert!(session.answer_ssh_password_and_remember(
            password.take().unwrap(),
            Zeroizing::new("fixture-password".into())
        ));
        wait(&mut || {
            session.is_alive() || session.runtime_state() == SessionRuntimeState::Disconnected
        });
        assert!(session.is_alive());
        session.disconnect();
        wait(&mut || session.runtime_state() == SessionRuntimeState::Disconnected);
        session.reconnect();
        wait(&mut || {
            password = session.ssh_password_prompts().try_recv().ok();
            password.is_some()
        });
        assert!(session.use_stored_ssh_password(password.take().unwrap()));
        wait(&mut || session.is_alive());
        session.disconnect();
        wait(&mut || session.runtime_state() == SessionRuntimeState::Disconnected);
        session.reconnect();
        wait(&mut || {
            password = session.ssh_password_prompts().try_recv().ok();
            password.is_some()
        });
        assert!(session.forget_stored_ssh_password(password.take().unwrap()));
        wait(&mut || {
            password = session.ssh_password_prompts().try_recv().ok();
            password.is_some()
        });
        assert_eq!(
            password.as_ref().unwrap().notice,
            Some(CredentialNotice::Deleted)
        );
        assert!(session.use_stored_ssh_password(password.take().unwrap()));
        wait(&mut || {
            password = session.ssh_password_prompts().try_recv().ok();
            password.is_some()
        });
        assert_eq!(
            password.as_ref().unwrap().notice,
            Some(CredentialNotice::NotFound)
        );
        session.shutdown();
        return;
    }
    let stale = password.take().unwrap();
    session.reconnect();
    assert!(!session.answer_ssh_password(stale, Some(Zeroizing::new("must-not-send".into()))));
    wait(&mut || {
        password = session.ssh_password_prompts().try_recv().ok();
        password.is_some()
    });
    let first = password.take().unwrap();
    assert_eq!(first.attempt, 1);
    assert!(session.answer_ssh_password(first, Some(Zeroizing::new("wrong".into()))));
    wait(&mut || {
        password = session.ssh_password_prompts().try_recv().ok();
        password.is_some()
    });
    let second = password.take().unwrap();
    assert_eq!(second.attempt, 2);
    assert!(session.answer_ssh_password(second, Some(Zeroizing::new("fixture-password".into()))));
    wait(&mut || {
        session.is_alive() || session.runtime_state() == SessionRuntimeState::Disconnected
    });
    assert!(session.is_alive());
    wait(&mut || {
        session
            .snapshot()
            .rows
            .iter()
            .any(|r| r.text.contains("EARLY_PTY"))
    });
    session.reconnect();
    wait(&mut || {
        password = session.ssh_password_prompts().try_recv().ok();
        password.is_some()
    });
    assert!(!session.answer_ssh_password(password.take().unwrap(), None));
    wait(&mut || session.runtime_state() == SessionRuntimeState::Disconnected);
    session.reconnect();
    wait(&mut || {
        password = session.ssh_password_prompts().try_recv().ok();
        password.is_some()
    });
    assert!(session.choose_ssh_keyboard_interactive(password.take().unwrap()));
    wait(&mut || {
        password = session.ssh_password_prompts().try_recv().ok();
        password.is_some()
    });
    let first = password.take().unwrap();
    assert!(
        matches!(&first.kind, SessionAuthPromptKind::KeyboardInteractive { question, echo: false, .. } if question == "Password: ")
    );
    assert!(session.answer_ssh_password(first, Some(Zeroizing::new("fixture-password".into()))));
    wait(&mut || {
        password = session.ssh_password_prompts().try_recv().ok();
        password.is_some()
    });
    let second = password.take().unwrap();
    assert!(
        matches!(&second.kind, SessionAuthPromptKind::KeyboardInteractive { question, echo: false, .. } if question == "OTP: ")
    );
    assert!(session.answer_ssh_password(second, Some(Zeroizing::new("123456".into()))));
    wait(&mut || {
        session.is_alive() || session.runtime_state() == SessionRuntimeState::Disconnected
    });
    assert!(session.is_alive());
    session.reconnect();
    wait(&mut || {
        password = session.ssh_password_prompts().try_recv().ok();
        password.is_some()
    });
    assert!(session.choose_ssh_keyboard_interactive(password.take().unwrap()));
    wait(&mut || {
        password = session.ssh_password_prompts().try_recv().ok();
        password.is_some()
    });
    let stale = password.take().unwrap();
    session.disconnect();
    assert!(!session.answer_ssh_password(stale, Some(Zeroizing::new("must-not-send".into()))));
    wait(&mut || session.runtime_state() == SessionRuntimeState::Disconnected);
    let dir = std::path::Path::new(&std::env::var("HOME").unwrap()).join(".metrotermGpu/ssh");
    for entry in std::fs::read_dir(dir).unwrap() {
        let content = std::fs::read(entry.unwrap().path()).unwrap();
        assert!(
            !content
                .windows(b"fixture-password".len())
                .any(|v| v == b"fixture-password")
        );
    }
    session.shutdown();
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::Ssh;
    profile.host = "127.0.0.1".into();
    profile.port = port.parse().unwrap();
    profile.username = "multi".into();
    let multi = TerminalSessionHandle::spawn(
        "multi",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let mut pending = None;
    wait(&mut || {
        pending = multi.ssh_password_prompts().try_recv().ok();
        pending.is_some()
    });
    assert!(multi.choose_ssh_keyboard_interactive(pending.take().unwrap()));
    for (expected, echo, secret) in [(1, true, "alpha"), (2, false, "beta")] {
        wait(&mut || {
            pending = multi.ssh_password_prompts().try_recv().ok();
            pending.is_some()
        });
        let question = pending.take().unwrap();
        assert!(
            matches!(question.kind, SessionAuthPromptKind::KeyboardInteractive { index, total: 2, echo: actual, .. } if index == expected && actual == echo)
        );
        assert!(multi.answer_ssh_password(question, Some(Zeroizing::new(secret.into()))));
    }
    wait(&mut || multi.is_alive() || multi.runtime_state() == SessionRuntimeState::Disconnected);
    assert!(multi.is_alive());
    multi.shutdown();
}

/// Opt-in local GUI fixture; never used with system accounts or secrets.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "manual GUI fixture"]
async fn desktop_gui_password_fixture() {
    let Ok(port_file) = std::env::var("METROTERM_GUI_PORT_FILE") else {
        return;
    };
    let host_key =
        russh::keys::load_secret_key(std::env::var("METROTERM_TEST_HOST_PRIVATE").unwrap(), None)
            .unwrap();
    let config = Arc::new(server::Config {
        keys: vec![host_key],
        auth_rejection_time: Duration::ZERO,
        ..Default::default()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    std::fs::write(port_file, listener.local_addr().unwrap().port().to_string()).unwrap();
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let config = config.clone();
        tokio::spawn(async move {
            if let Ok(session) = server::run_stream(config, stream, TestServer { round: 0 }).await {
                let _ = session.await;
            }
        });
    }
}

#[test]
#[ignore = "spawned by controlled SSH server integration"]
fn desktop_mfa_child() {
    use metroterm_session::{
        ConnectionProfile, CredentialNotice, SessionRuntimeState, TerminalSessionHandle,
        TransportKind,
    };
    use metroterm_theme::TerminalScheme;
    use metroterm_vt::TerminalGridSize;
    use zeroize::Zeroizing;
    let Ok(port) = std::env::var("METROTERM_MFA_PORT") else {
        return;
    };
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::Ssh;
    profile.host = "127.0.0.1".into();
    profile.port = port.parse().unwrap();
    profile.username = "mfa".into();
    let session = TerminalSessionHandle::spawn(
        "mfa",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let wait = |f: &mut dyn FnMut() -> bool| {
        let end = std::time::Instant::now() + Duration::from_secs(20);
        while !f() {
            assert!(std::time::Instant::now() < end, "MFA timeout");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let mut host = None;
    wait(&mut || {
        host = session.ssh_host_key_prompts().try_recv().ok();
        host.is_some()
    });
    assert!(session.answer_ssh_prompt(host.unwrap(), true));
    let mut prompt = None;
    wait(&mut || {
        prompt = session.ssh_password_prompts().try_recv().ok();
        prompt.is_some()
    });
    assert!(session.answer_ssh_password_and_remember(
        prompt.take().unwrap(),
        Zeroizing::new("fixture-password".into())
    ));
    wait(&mut || {
        prompt = session.ssh_password_prompts().try_recv().ok();
        prompt.is_some()
    });
    assert_eq!(prompt.as_ref().unwrap().attempt, 1);
    assert_eq!(
        prompt.as_ref().unwrap().notice,
        Some(CredentialNotice::NextFactor {
            password: false,
            keyboard: true,
            public_key: false
        })
    );
    // Wrong method is rejected locally, without losing the first factor.
    assert!(session.answer_ssh_password(
        prompt.take().unwrap(),
        Some(Zeroizing::new("not-sent".into()))
    ));
    wait(&mut || {
        prompt = session.ssh_password_prompts().try_recv().ok();
        prompt.is_some()
    });
    assert_eq!(prompt.as_ref().unwrap().attempt, 1);
    assert!(session.choose_ssh_keyboard_interactive(prompt.take().unwrap()));
    wait(&mut || {
        prompt = session.ssh_password_prompts().try_recv().ok();
        prompt.is_some()
    });
    assert!(
        session.answer_ssh_password(prompt.take().unwrap(), Some(Zeroizing::new("wrong".into())))
    );
    wait(&mut || {
        prompt = session.ssh_password_prompts().try_recv().ok();
        prompt.is_some()
    });
    assert_eq!(prompt.as_ref().unwrap().attempt, 2);
    // Cancellation after partial success must not save the selected password.
    assert!(!session.answer_ssh_password(prompt.take().unwrap(), None));
    wait(&mut || session.runtime_state() == SessionRuntimeState::Disconnected);
    session.reconnect();
    wait(&mut || {
        prompt = session.ssh_password_prompts().try_recv().ok();
        prompt.is_some()
    });
    if std::env::var("METROTERM_CRED_TEST").as_deref() == Ok("1") {
        assert!(session.use_stored_ssh_password(prompt.take().unwrap()));
        wait(&mut || {
            prompt = session.ssh_password_prompts().try_recv().ok();
            prompt.is_some()
        });
        assert_eq!(
            prompt.as_ref().unwrap().notice,
            Some(CredentialNotice::NotFound)
        );
    }
    assert!(session.answer_ssh_password_and_remember(
        prompt.take().unwrap(),
        Zeroizing::new("fixture-password".into())
    ));
    wait(&mut || {
        prompt = session.ssh_password_prompts().try_recv().ok();
        prompt.is_some()
    });
    let stale_factor = prompt.take().unwrap();
    session.reconnect();
    assert!(!session.choose_ssh_keyboard_interactive(stale_factor));
    wait(&mut || {
        prompt = session.ssh_password_prompts().try_recv().ok();
        prompt.is_some()
    });
    if std::env::var("METROTERM_CRED_TEST").as_deref() == Ok("1") {
        assert!(session.use_stored_ssh_password(prompt.take().unwrap()));
        wait(&mut || {
            prompt = session.ssh_password_prompts().try_recv().ok();
            prompt.is_some()
        });
        assert_eq!(
            prompt.as_ref().unwrap().notice,
            Some(CredentialNotice::NotFound)
        );
    }
    assert!(session.answer_ssh_password_and_remember(
        prompt.take().unwrap(),
        Zeroizing::new("fixture-password".into())
    ));
    wait(&mut || {
        prompt = session.ssh_password_prompts().try_recv().ok();
        prompt.is_some()
    });
    assert!(session.choose_ssh_keyboard_interactive(prompt.take().unwrap()));
    wait(&mut || {
        prompt = session.ssh_password_prompts().try_recv().ok();
        prompt.is_some()
    });
    assert!(session.answer_ssh_password(
        prompt.take().unwrap(),
        Some(Zeroizing::new("123456".into()))
    ));
    wait(&mut || {
        session.is_alive() || session.runtime_state() == SessionRuntimeState::Disconnected
    });
    assert!(session.is_alive(), "MFA failed");
    if std::env::var("METROTERM_CRED_TEST").as_deref() == Ok("1") {
        session.disconnect();
        wait(&mut || session.runtime_state() == SessionRuntimeState::Disconnected);
        session.reconnect();
        wait(&mut || {
            prompt = session.ssh_password_prompts().try_recv().ok();
            prompt.is_some()
        });
        assert!(session.use_stored_ssh_password(prompt.take().unwrap()));
        wait(&mut || {
            prompt = session.ssh_password_prompts().try_recv().ok();
            prompt.is_some()
        });
        assert_eq!(
            prompt.as_ref().unwrap().notice,
            Some(CredentialNotice::NextFactor {
                password: false,
                keyboard: true,
                public_key: false
            })
        );
    }
    session.shutdown();
}

#[test]
#[ignore = "spawned by controlled SSH server integration"]
fn desktop_mfa_key_child() {
    use metroterm_session::{
        ConnectionProfile, CredentialNotice, SessionRuntimeState, SshAuthPreference,
        TerminalSessionHandle, TransportKind,
    };
    use metroterm_theme::TerminalScheme;
    use metroterm_vt::TerminalGridSize;
    use zeroize::Zeroizing;
    let Ok(mode) = std::env::var("METROTERM_MFA_KEY_MODE") else {
        return;
    };
    let mut profile = ConnectionProfile::local_default();
    profile.transport = TransportKind::Ssh;
    profile.host = "127.0.0.1".into();
    profile.port = std::env::var("METROTERM_MFA_PORT")
        .unwrap()
        .parse()
        .unwrap();
    profile.username = if mode == "preset-keyboard" {
        "test"
    } else {
        "mfa-key"
    }
    .into();
    profile.ssh_auth = match mode.as_str() {
        "preset-key" => SshAuthPreference::PrivateKey,
        "preset-agent" | "missing-agent" => SshAuthPreference::Agent,
        "preset-password" => SshAuthPreference::Password,
        "preset-keyboard" => SshAuthPreference::KeyboardInteractive,
        _ => SshAuthPreference::Auto,
    };
    let session = TerminalSessionHandle::spawn(
        "mfa-key",
        profile,
        TerminalGridSize::default(),
        TerminalScheme::dark(),
        true,
    )
    .unwrap();
    let wait = |f: &mut dyn FnMut() -> bool| {
        let end = std::time::Instant::now() + Duration::from_secs(20);
        while !f() {
            assert!(std::time::Instant::now() < end, "timeout");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let mut host = None;
    wait(&mut || {
        host = session.ssh_host_key_prompts().try_recv().ok();
        host.is_some()
    });
    assert!(session.answer_ssh_prompt(host.unwrap(), true));
    if mode == "missing-agent" {
        wait(&mut || session.runtime_state() == SessionRuntimeState::Disconnected);
        assert!(
            session.ssh_password_prompts().try_recv().is_err(),
            "agent-only must not fall back"
        );
        session.shutdown();
        return;
    }
    let mut prompt = None;
    wait(&mut || {
        prompt = session.ssh_password_prompts().try_recv().ok();
        prompt.is_some()
    });
    if mode == "preset-password" {
        assert_eq!(
            prompt.as_ref().unwrap().notice,
            None,
            "password preference must skip the available agent"
        );
        assert!(!session.answer_ssh_password(prompt.take().unwrap(), None));
        session.shutdown();
        return;
    }
    if mode == "preset-keyboard" {
        assert!(matches!(
            prompt.as_ref().unwrap().kind,
            metroterm_session::SessionAuthPromptKind::KeyboardInteractive { .. }
        ));
        assert!(session.answer_ssh_password(
            prompt.take().unwrap(),
            Some(Zeroizing::new("fixture-password".into()))
        ));
        wait(&mut || {
            prompt = session.ssh_password_prompts().try_recv().ok();
            prompt.is_some()
        });
        assert!(session.answer_ssh_password(
            prompt.take().unwrap(),
            Some(Zeroizing::new("123456".into()))
        ));
        wait(&mut || {
            session.is_alive() || session.runtime_state() == SessionRuntimeState::Disconnected
        });
        assert!(session.is_alive(), "keyboard preset failed");
        session.shutdown();
        return;
    }
    if mode == "key" || mode == "preset-key" {
        if mode == "key" {
            assert!(session.choose_ssh_private_key(prompt.take().unwrap()));
            wait(&mut || {
                prompt = session.ssh_password_prompts().try_recv().ok();
                prompt.is_some()
            });
        }
        assert!(matches!(
            prompt.as_ref().unwrap().kind,
            metroterm_session::SessionAuthPromptKind::PrivateKeyPath
        ));
        assert!(session.answer_ssh_password(
            prompt.take().unwrap(),
            Some(Zeroizing::new(
                std::env::var("METROTERM_TEST_SSH_KEY").unwrap()
            ))
        ));
        wait(&mut || {
            prompt = session.ssh_password_prompts().try_recv().ok();
            prompt.is_some()
        });
        assert!(session.answer_ssh_password(
            prompt.take().unwrap(),
            Some(Zeroizing::new("test-passphrase".into()))
        ));
        wait(&mut || {
            prompt = session.ssh_password_prompts().try_recv().ok();
            prompt.is_some()
        });
    }
    assert_eq!(
        prompt.as_ref().unwrap().notice,
        Some(CredentialNotice::NextFactor {
            password: false,
            keyboard: true,
            public_key: false
        })
    );
    assert!(session.choose_ssh_keyboard_interactive(prompt.take().unwrap()));
    wait(&mut || {
        prompt = session.ssh_password_prompts().try_recv().ok();
        prompt.is_some()
    });
    assert!(session.answer_ssh_password(
        prompt.take().unwrap(),
        Some(Zeroizing::new("123456".into()))
    ));
    wait(&mut || {
        session.is_alive() || session.runtime_state() == SessionRuntimeState::Disconnected
    });
    assert!(session.is_alive(), "{mode} MFA session did not connect");
    session.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires generated fixture host key"]
async fn accepting_an_unknown_host_key_once_does_not_persist_it() {
    let host_key =
        russh::keys::load_secret_key(std::env::var("METROTERM_TEST_HOST_PRIVATE").unwrap(), None)
            .unwrap();
    let config = Arc::new(server::Config {
        keys: vec![host_key],
        auth_rejection_time: Duration::ZERO,
        ..Default::default()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let config = config.clone();
            tokio::spawn(async move {
                if let Ok(session) =
                    server::run_stream(config, stream, TestServer { round: 0 }).await
                {
                    let _ = session.await;
                }
            });
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("known");
    let (tx, rx) = async_channel::bounded::<HostKeyPrompt>(4);

    // "Accept once" completes the handshake without writing known_hosts.
    let connect = tokio::spawn({
        let store = store.clone();
        let tx = tx.clone();
        async move { SshConnection::connect("127.0.0.1", port, store, tx).await }
    });
    rx.recv()
        .await
        .unwrap()
        .answer
        .send(metroterm_session::HostKeyDecision::AcceptOnce)
        .await
        .unwrap();
    let client = connect.await.unwrap().unwrap();
    client.disconnect().await.unwrap();
    assert!(!store.join("known_hosts").exists());

    // The next connection has to ask again because nothing was persisted.
    let connect = tokio::spawn({
        let store = store.clone();
        let tx = tx.clone();
        async move { SshConnection::connect("127.0.0.1", port, store, tx).await }
    });
    let prompt = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("unknown host key should be asked again")
        .unwrap();
    assert_eq!(prompt.identity.port, port);
    prompt
        .answer
        .send(metroterm_session::HostKeyDecision::Reject)
        .await
        .unwrap();
    assert!(connect.await.unwrap().is_err());
    assert!(!store.join("known_hosts").exists());
}
