//! A small server-side `MaxSessions` regression: the probe must never be able
//! to cost the pane its PTY channel.
use metroterm_session::ssh::{HostKeyPrompt, SshConnection};
use russh::{Channel, ChannelId, Pty, server};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// A host with `MaxSessions 1` in effect: a second concurrent session channel
/// is refused while the first is open, exactly what an sshd with a small
/// `MaxSessions` (or a pooled connection whose slots other panes use) does.
struct SessionLimitedServer {
    open: Arc<AtomicUsize>,
    refused: Arc<AtomicUsize>,
}

impl server::Handler for SessionLimitedServer {
    type Error = russh::Error;

    async fn auth_password(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<server::Auth, Self::Error> {
        Ok(if user == "test" && password == "fixture-password" {
            server::Auth::Accept
        } else {
            server::Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Result<(), Self::Error> {
        if self.open.load(Ordering::SeqCst) >= 1 {
            self.refused.fetch_add(1, Ordering::SeqCst);
            reply
                .reject(russh::ChannelOpenFailure::ResourceShortage)
                .await;
            return Ok(());
        }
        self.open.fetch_add(1, Ordering::SeqCst);
        reply.accept().await;
        Ok(())
    }

    async fn channel_close(
        &mut self,
        _: ChannelId,
        _: &mut server::Session,
    ) -> Result<(), Self::Error> {
        self.open.fetch_sub(1, Ordering::SeqCst);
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

/// System randomness for generating the ephemeral host key, so the test does
/// not depend on the ignored fixture's generated key.
struct TestRng;

impl ssh_key::rand_core::TryRng for TestRng {
    type Error = ssh_key::rand_core::Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        let mut bytes = [0u8; 4];
        self.try_fill_bytes(&mut bytes)?;
        Ok(u32::from_ne_bytes(bytes))
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        let mut bytes = [0u8; 8];
        self.try_fill_bytes(&mut bytes)?;
        Ok(u64::from_ne_bytes(bytes))
    }

    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
        getrandom::fill(dst).expect("system randomness unavailable");
        Ok(())
    }
}

impl ssh_key::rand_core::TryCryptoRng for TestRng {}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pty_channel_opens_when_the_probe_cannot_get_a_session() {
    let host_key = ssh_key::PrivateKey::random(&mut TestRng, ssh_key::Algorithm::Ed25519).unwrap();
    let config = Arc::new(server::Config {
        keys: vec![host_key],
        auth_rejection_time: Duration::ZERO,
        ..Default::default()
    });
    let open = Arc::new(AtomicUsize::new(0));
    let refused = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn({
        let open = open.clone();
        let refused = refused.clone();
        async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let config = config.clone();
                let handler = SessionLimitedServer {
                    open: open.clone(),
                    refused: refused.clone(),
                };
                tokio::spawn(async move {
                    if let Ok(session) = server::run_stream(config, stream, handler).await {
                        let _ = session.await;
                    }
                });
            }
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("known");
    let (tx, rx) = async_channel::bounded::<HostKeyPrompt>(4);
    let connect = tokio::spawn({
        let store = store.clone();
        async move { SshConnection::connect("127.0.0.1", port, store, tx).await }
    });
    let prompt = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("host key prompt")
        .unwrap();
    prompt
        .answer
        .send(metroterm_session::HostKeyDecision::AcceptAndSave)
        .await
        .unwrap();
    let mut client = connect.await.unwrap().unwrap();
    assert!(
        client
            .password("test", "fixture-password".into())
            .await
            .unwrap()
    );

    // The probe needs a second session channel, which this host refuses while
    // the PTY channel is open. Opening the PTY first must leave the session
    // usable: the probe fails and the shell request falls back to plain.
    let mut pty = tokio::time::timeout(Duration::from_secs(15), client.open_pty("xterm-256color", 80, 24, 800, 480))
        .await
        .expect("open_pty must not wait out the probe timeout")
        .expect("the PTY channel must not be refused because of the probe");
    assert_eq!(
        refused.load(Ordering::SeqCst),
        1,
        "the probe channel should have been the only refusal"
    );

    let mut early = Vec::new();
    for _ in 0..2 {
        if let Some(russh::ChannelMsg::Data { data }) = pty.wait().await {
            early.extend_from_slice(&data);
        }
    }
    assert_eq!(early, b"EARLY_PTYEARLY_SHELL");

    pty.close().await.unwrap();
    client.disconnect().await.unwrap();
}
