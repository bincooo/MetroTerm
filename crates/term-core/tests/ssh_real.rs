//! Run with a disposable OpenSSH daemon using scripts/tests/test-ssh-integration.sh.
use russh::ChannelMsg;
use std::path::PathBuf;
use std::time::Duration;
use term_core::known_hosts::KnownHosts;
use term_core::ssh::{HostKeyPrompt, SshConnection, SshPty};

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("missing {name}"))
}
async fn output_contains(pty: &mut SshPty, marker: &str) {
    let mut output = Vec::new();
    tokio::time::timeout(Duration::from_secs(12), async {
        while !String::from_utf8_lossy(&output).contains(marker) {
            match pty.wait().await {
                Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                    output.extend_from_slice(&data)
                }
                None | Some(ChannelMsg::Close) => {
                    panic!("SSH channel closed before expected output")
                }
                _ => {}
            }
            assert!(output.len() < 1024 * 1024);
        }
    })
    .await
    .expect("SSH output timeout");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires disposable sshd fixture"]
async fn ssh_host_verification_authentication_and_independent_pty_channels() {
    let port = env("METROTERM_TEST_SSH_PORT").parse().unwrap();
    let username = env("METROTERM_TEST_SSH_USER");
    let key = PathBuf::from(env("METROTERM_TEST_SSH_KEY"));
    let parent = tempfile::tempdir().unwrap();
    let store = parent.path().join("trust");
    let (prompts, questions) = async_channel::bounded::<HostKeyPrompt>(4);

    // Rejecting an unknown key must not pin it or authenticate.
    let task = tokio::spawn({
        let store = store.clone();
        let prompts = prompts.clone();
        async move { SshConnection::connect("127.0.0.1", port, store, prompts).await }
    });
    let prompt = questions.recv().await.unwrap();
    assert_eq!(prompt.identity.port, port);
    assert_eq!(prompt.identity.algorithm, "ssh-ed25519");
    assert!(prompt.identity.fingerprint.starts_with("SHA256:"));
    prompt
        .answer
        .send(term_core::HostKeyDecision::Reject)
        .await
        .unwrap();
    assert!(task.await.unwrap().is_err());
    assert!(!store.join("known_hosts").exists());

    // No UI receiver also fails closed instead of accepting an unknown key.
    let unattended = parent.path().join("unattended");
    let (unattended_tx, unattended_rx) = async_channel::bounded(1);
    drop(unattended_rx);
    assert!(
        SshConnection::connect("127.0.0.1", port, &unattended, unattended_tx)
            .await
            .is_err()
    );
    assert!(!unattended.join("known_hosts").exists());

    // Accept only the key actually shown to the user.
    let task = tokio::spawn({
        let store = store.clone();
        let prompts = prompts.clone();
        async move { SshConnection::connect("127.0.0.1", port, store, prompts).await }
    });
    let prompt = questions.recv().await.unwrap();
    prompt
        .answer
        .send(term_core::HostKeyDecision::AcceptAndSave)
        .await
        .unwrap();
    let mut connection = task.await.unwrap().unwrap();
    assert!(
        connection
            .open_pty("xterm-256color", 80, 24, 800, 480)
            .await
            .is_err()
    );
    assert!(
        !connection
            .password(&username, "deliberately-wrong-test-password".to_owned())
            .await
            .unwrap()
    );
    assert!(
        connection
            .private_key(&username, &key, Some("incorrect-passphrase"))
            .await
            .is_err()
    );
    assert!(
        connection
            .private_key(&username, &key, Some("test-passphrase"))
            .await
            .unwrap()
    );
    let mut first = connection
        .open_pty("xterm-256color", 80, 24, 800, 480)
        .await
        .unwrap();
    let mut second = connection
        .open_pty("xterm-256color", 90, 25, 900, 500)
        .await
        .unwrap();
    first
        .send(b"stty -echo; printf 'FIRST_%s\\n' OK\n")
        .await
        .unwrap();
    second
        .send(b"stty -echo; printf 'SECOND_%s\\n' OK\n")
        .await
        .unwrap();
    output_contains(&mut first, "FIRST_OK").await;
    output_contains(&mut second, "SECOND_OK").await;
    second.resize(95, 33, 950, 660).await.unwrap();
    second.send(b"stty size\n").await.unwrap();
    output_contains(&mut second, "33 95").await;
    first.close().await.unwrap();
    second.send(b"printf 'SURVIVED_%s\\n' OK\n").await.unwrap();
    output_contains(&mut second, "SURVIVED_OK").await;
    second.close().await.unwrap();
    connection.disconnect().await.unwrap();

    // Known key reconnects without another approval.
    let known = SshConnection::connect("127.0.0.1", port, store.clone(), prompts.clone())
        .await
        .unwrap();
    assert!(questions.try_recv().is_err());
    known.disconnect().await.unwrap();

    // A dedicated disposable ssh-agent is provisioned by the fixture script.
    let mut via_agent = SshConnection::connect("127.0.0.1", port, store.clone(), prompts.clone())
        .await
        .unwrap();
    assert!(via_agent.agent(&username).await.unwrap());
    let mut agent_shell = via_agent
        .open_pty("xterm-256color", 80, 24, 800, 480)
        .await
        .unwrap();
    agent_shell
        .send(b"stty -echo; printf 'AGENT_%s\\n' OK\n")
        .await
        .unwrap();
    output_contains(&mut agent_shell, "AGENT_OK").await;
    agent_shell.close().await.unwrap();
    via_agent.disconnect().await.unwrap();

    // A deliberately different pinned key causes an unconditional rejection.
    let changed_dir = parent.path().join("changed");
    let other_key = ssh_key::PublicKey::from_openssh(
        &std::fs::read_to_string(env("METROTERM_TEST_OTHER_HOST_KEY")).unwrap(),
    )
    .unwrap();
    KnownHosts::new(&changed_dir)
        .accept("127.0.0.1", port, &other_key)
        .unwrap();
    assert!(
        SshConnection::connect("127.0.0.1", port, changed_dir, prompts.clone())
            .await
            .is_err()
    );
    assert!(questions.try_recv().is_err());

    // Cancelling a pending handshake closes its question receiver.
    let cancel_dir = parent.path().join("cancel");
    let task = tokio::spawn(async move {
        SshConnection::connect("127.0.0.1", port, cancel_dir, prompts).await
    });
    let pending = questions.recv().await.unwrap();
    task.abort();
    let _ = task.await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if pending.answer.is_closed() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("cancelled handshake retained its prompt receiver");
}
