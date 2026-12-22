//! SSH transport primitives used by the desktop session worker.
//! Host-key checks are mandatory; no credential is written to configuration.
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::known_hosts::{HostIdentity, KnownHosts, Verification};
use crate::shell_integration::remote;
use anyhow::{Context, Result, bail};
use async_channel::Sender;
use russh::{Channel, ChannelMsg, client, keys::PublicKeyOrCertificate};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(120);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_OUTPUT_LIMIT: usize = 8 * 1024;

/// An approval is bound to this connection and exact host key. Dropping the
/// sender or answering `Reject` rejects the connection.
pub struct HostKeyPrompt {
    pub identity: HostIdentity,
    pub answer: Sender<crate::HostKeyDecision>,
}

struct Verifier {
    host: String,
    port: u16,
    store: PathBuf,
    prompts: Sender<HostKeyPrompt>,
    cancel: tokio::sync::watch::Receiver<bool>,
    fingerprint: Arc<parking_lot::Mutex<Option<String>>>,
    remote_forwards: Arc<crate::tunnel::remote::Registry>,
}
impl client::Handler for Verifier {
    type Error = anyhow::Error;
    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<client::Msg>,
        address: &str,
        port: u32,
        _origin: &str,
        _origin_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<()> {
        if self.remote_forwards.deliver(address, port, channel) {
            reply.accept().await;
        }
        // Dropping the reply rejects unregistered or overloaded forwarding channels.
        Ok(())
    }
    async fn check_server_key(&mut self, presented: &PublicKeyOrCertificate) -> Result<bool> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = presented else {
            bail!("SSH host certificates are not yet supported");
        };
        let host = self.host.clone();
        let port = self.port;
        let path = self.store.clone();
        let key = key.clone();
        *self.fingerprint.lock() = Some(key.fingerprint(ssh_key::HashAlg::Sha256).to_string());
        let lookup_host = host.clone();
        let lookup_key = key.clone();
        let lookup_path = path.clone();
        let verification = tokio::task::spawn_blocking(move || {
            KnownHosts::new(lookup_path).verify(&lookup_host, port, &lookup_key)
        })
        .await??;
        match verification {
            Verification::Known => Ok(true),
            Verification::Changed {
                offered,
                known_fingerprint,
            } => bail!(
                "SSH host key changed for {}:{} (expected {}, received {})",
                offered.host,
                offered.port,
                known_fingerprint,
                offered.fingerprint
            ),
            Verification::Unknown(identity) => {
                let (answer, response) = async_channel::bounded(1);
                self.prompts
                    .try_send(HostKeyPrompt { identity, answer })
                    .map_err(|_| anyhow::anyhow!("No available SSH host key confirmation"))?;
                let decision = tokio::select! {
                    answer = response.recv() => answer.unwrap_or(crate::HostKeyDecision::Reject),
                    _ = self.cancel.changed() => crate::HostKeyDecision::Reject,
                };
                match decision {
                    crate::HostKeyDecision::Reject => Ok(false),
                    crate::HostKeyDecision::AcceptOnce => Ok(true),
                    crate::HostKeyDecision::AcceptAndSave => {
                        let result = tokio::task::spawn_blocking(move || {
                            KnownHosts::new(path).accept(&host, port, &key)
                        })
                        .await??;
                        match result {
                            Verification::Known => Ok(true),
                            Verification::Changed { .. } => {
                                bail!("SSH host key changed while confirmation was pending")
                            }
                            Verification::Unknown(_) => bail!("SSH host key was not saved"),
                        }
                    }
                }
            }
        }
    }
}

trait SshStream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> SshStream for T {}

/// One authenticated SSH connection can own many independent channels.
pub struct SshConnection {
    handle: client::Handle<Verifier>,
    authenticated: bool,
    fingerprint: String,
    _cancel: tokio::sync::watch::Sender<bool>,
    remote_forwards: Arc<crate::tunnel::remote::Registry>,
}
impl SshConnection {
    pub async fn connect(
        host: &str,
        port: u16,
        store: impl Into<PathBuf>,
        prompts: Sender<HostKeyPrompt>,
    ) -> Result<Self> {
        Self::connect_inner(host, port, store.into(), prompts, None).await
    }

    pub(super) async fn connect_via_proxy(
        host: &str,
        port: u16,
        store: PathBuf,
        prompts: Sender<HostKeyPrompt>,
        proxy: crate::ProxySpec,
        credentials: Option<crate::proxy::ProxyCredentials>,
        cancelled: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<Self> {
        if proxy == crate::ProxySpec::None {
            return Self::connect(host, port, store, prompts).await;
        }
        let destination = host.to_owned();
        let stream = tokio::task::spawn_blocking(move || {
            crate::proxy::connect(&proxy, &destination, port, credentials.as_ref(), &cancelled)
        })
        .await??;
        stream.set_nonblocking(true)?;
        let stream = tokio::net::TcpStream::from_std(stream)?;
        Self::connect_inner(host, port, store, prompts, Some(Box::new(stream))).await
    }

    pub(super) async fn connect_via_channel(
        host: &str,
        port: u16,
        store: PathBuf,
        prompts: Sender<HostKeyPrompt>,
        channel: Channel<client::Msg>,
    ) -> Result<Self> {
        Self::connect_inner(
            host,
            port,
            store,
            prompts,
            Some(Box::new(channel.into_stream())),
        )
        .await
    }

    async fn connect_inner(
        host: &str,
        port: u16,
        store: PathBuf,
        prompts: Sender<HostKeyPrompt>,
        stream: Option<Box<dyn SshStream>>,
    ) -> Result<Self> {
        if host.is_empty() || port == 0 {
            bail!("SSH host and port are required");
        }
        let (cancel, cancel_rx) = tokio::sync::watch::channel(false);
        let fingerprint = Arc::new(parking_lot::Mutex::new(None));
        let remote_forwards = Arc::new(crate::tunnel::remote::Registry::default());
        let handler = Verifier {
            host: host.to_owned(),
            port,
            store,
            prompts,
            cancel: cancel_rx,
            fingerprint: fingerprint.clone(),
            remote_forwards: remote_forwards.clone(),
        };
        let config = Arc::new(client::Config::default());
        let handle = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
            if let Some(stream) = stream {
                client::connect_stream(config, stream, handler).await
            } else {
                client::connect(config, (host, port), handler).await
            }
        })
        .await
        .context("SSH handshake timed out")??;
        let fingerprint = fingerprint
            .lock()
            .clone()
            .ok_or_else(|| anyhow::anyhow!("SSH server key was not verified"))?;
        Ok(Self {
            handle,
            authenticated: false,
            fingerprint,
            _cancel: cancel,
            remote_forwards,
        })
    }
    /// Whether the underlying SSH connection has already terminated.
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    /// Only available after the complete host-key verification handshake.
    pub fn server_fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Returns true only after full authentication; use `password_result` for multi-factor progress.
    pub async fn password(&mut self, username: &str, password: String) -> Result<bool> {
        Ok(self.password_result(username, password).await?.success())
    }
    pub async fn password_result(
        &mut self,
        username: &str,
        password: String,
    ) -> Result<client::AuthResult> {
        let result = self
            .handle
            .authenticate_password(username, password)
            .await?;
        self.authenticated = result.success();
        Ok(result)
    }
    /// Returns true only after full authentication; use `private_key_result` for multi-factor progress.
    pub async fn private_key(
        &mut self,
        username: &str,
        path: &Path,
        passphrase: Option<&str>,
    ) -> Result<bool> {
        Ok(self
            .private_key_result(username, path, passphrase)
            .await?
            .success())
    }
    pub async fn private_key_result(
        &mut self,
        username: &str,
        path: &Path,
        passphrase: Option<&str>,
    ) -> Result<client::AuthResult> {
        // Key parsing/decryption can be expensive, so do it away from the async reactor.
        let path = path.to_owned();
        let passphrase = passphrase.map(|value| zeroize::Zeroizing::new(value.to_owned()));
        let key = tokio::task::spawn_blocking(move || -> Result<_> {
            use std::io::Read;
            const MAX_KEY_SIZE: u64 = 2 * 1024 * 1024;
            let file = std::fs::File::open(path)?;
            let mut encoded = zeroize::Zeroizing::new(String::new());
            file.take(MAX_KEY_SIZE + 1).read_to_string(&mut encoded)?;
            if encoded.len() as u64 > MAX_KEY_SIZE {
                bail!("SSH private key file is too large");
            }
            Ok(russh::keys::decode_secret_key(
                &encoded,
                passphrase.as_deref().map(String::as_str),
            )?)
        })
        .await??;
        let hash = if key.algorithm().is_rsa() {
            self.handle
                .best_supported_rsa_hash()
                .await?
                .flatten()
                .ok_or_else(|| {
                    anyhow::anyhow!("Server does not advertise a safe RSA signature algorithm")
                })?
                .into()
        } else {
            None
        };
        let key = russh::keys::PrivateKeyWithHashAlg::new(Arc::new(key), hash);
        let result = self.handle.authenticate_publickey(username, key).await?;
        self.authenticated = result.success();
        Ok(result)
    }
    #[cfg(any(unix, windows))]
    /// Returns true only after full authentication; use `agent_result` for multi-factor progress.
    pub async fn agent(&mut self, username: &str) -> Result<bool> {
        Ok(self
            .agent_result(username)
            .await?
            .is_some_and(|result| result.success()))
    }
    #[cfg(any(unix, windows))]
    pub async fn agent_result(&mut self, username: &str) -> Result<Option<client::AuthResult>> {
        #[cfg(unix)]
        let mut agent = russh::keys::agent::client::AgentClient::connect_env()
            .await?
            .dynamic();
        #[cfg(windows)]
        let mut agent = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            russh::keys::agent::client::AgentClient::connect_named_pipe(
                r"\\.\pipe\openssh-ssh-agent",
            ),
        )
        .await
        .context("SSH agent connection timed out")??
        .dynamic();
        let binding = self
            .handle
            .agent_session_binding()
            .ok_or_else(|| anyhow::anyhow!("SSH agent session binding is unavailable"))?;
        // Fail closed rather than silently bypassing destination-constrained agent keys.
        agent
            .bind_session(binding, false)
            .await
            .context("SSH agent session binding failed")?;
        let keys = agent.request_identities().await?;
        for identity in keys {
            let russh::keys::agent::AgentIdentity::PublicKey { key, .. } = identity else {
                continue;
            };
            let hash = if key.algorithm().is_rsa() {
                let Some(Some(hash)) = self.handle.best_supported_rsa_hash().await? else {
                    continue;
                };
                Some(hash)
            } else {
                None
            };
            let result = self
                .handle
                .authenticate_publickey_with(username, key, hash, &mut agent)
                .await?;
            self.authenticated = result.success();
            match &result {
                client::AuthResult::Success
                | client::AuthResult::Failure {
                    partial_success: true,
                    ..
                } => return Ok(Some(result)),
                client::AuthResult::Failure {
                    remaining_methods, ..
                } if !remaining_methods.is_empty()
                    && !remaining_methods.contains(&russh::MethodKind::PublicKey) =>
                {
                    return Ok(Some(result));
                }
                _ => {}
            }
        }
        self.authenticated = false;
        Ok(None)
    }
    pub async fn keyboard_start(
        &mut self,
        username: &str,
    ) -> Result<client::KeyboardInteractiveAuthResponse> {
        let result = self
            .handle
            .authenticate_keyboard_interactive_start(username, None::<String>)
            .await?;
        self.authenticated = matches!(result, client::KeyboardInteractiveAuthResponse::Success);
        Ok(result)
    }
    pub async fn keyboard_respond(
        &mut self,
        responses: Vec<String>,
    ) -> Result<client::KeyboardInteractiveAuthResponse> {
        let result = self
            .handle
            .authenticate_keyboard_interactive_respond(responses)
            .await?;
        self.authenticated = matches!(result, client::KeyboardInteractiveAuthResponse::Success);
        Ok(result)
    }
    pub fn remote_registry(&self) -> Arc<crate::tunnel::remote::Registry> {
        self.remote_forwards.clone()
    }
    pub async fn request_remote_forward(&self, port: u16) -> Result<()> {
        if !self.authenticated {
            bail!("SSH authentication has not completed");
        }
        self.handle.tcpip_forward("127.0.0.1", port.into()).await?;
        Ok(())
    }
    pub async fn cancel_remote_forward(&self, port: u16) -> Result<()> {
        self.handle
            .cancel_tcpip_forward("127.0.0.1", port.into())
            .await?;
        Ok(())
    }
    pub async fn open_session_channel(&self) -> Result<Channel<client::Msg>> {
        if !self.authenticated {
            bail!("SSH authentication has not completed");
        }
        Ok(self.handle.channel_open_session().await?)
    }

    pub async fn open_direct_tcpip(&self, host: &str, port: u16) -> Result<Channel<client::Msg>> {
        if !self.authenticated {
            bail!("SSH authentication has not completed");
        }
        if host.is_empty() || port == 0 {
            bail!("Forward destination host and port are required");
        }
        Ok(self
            .handle
            .channel_open_direct_tcpip(host, port.into(), "127.0.0.1", 0)
            .await?)
    }

    /// The far shell, when it is one the integration can instrument.
    ///
    /// The probe runs on a session channel of its own, opened only after the
    /// caller's PTY channel already exists. Every failure — no channel, no
    /// answer within the timeout, output that is not a known shell, or cmd.exe
    /// answering — is `None`: the caller then asks for a plain shell, which is
    /// exactly what this host had before. Opening the probe second means a
    /// server with a small `MaxSessions` (or a pooled connection whose slots
    /// other panes already use) can refuse the probe without ever costing the
    /// session the user asked for; the probe channel's close is then also off
    /// the critical path of any later channel open in `open_pty`.
    async fn probe_remote_shell(&self) -> Option<(remote::RemoteShell, String)> {
        let channel = self.open_session_channel().await.ok()?;
        let mut guard = PendingChannel(Some(channel));
        let channel = guard.0.as_mut()?;
        tokio::time::timeout(PROBE_TIMEOUT, channel.exec(true, remote::PROBE_COMMAND))
            .await
            .ok()?
            .ok()?;

        let mut output = Vec::new();
        let collect = async {
            while let Some(message) = channel.wait().await {
                match message {
                    ChannelMsg::Data { data } => {
                        output.extend_from_slice(&data);
                        if output.len() >= PROBE_OUTPUT_LIMIT {
                            break;
                        }
                    }
                    // A rejected exec request produces no answer, so stop at
                    // once instead of waiting out the timeout. ExtendedData is
                    // stderr, not the answer: a warning printed before the
                    // marker must never be mistaken for `$SHELL`.
                    ChannelMsg::Eof | ChannelMsg::Close | ChannelMsg::Failure => break,
                    _ => {}
                }
            }
        };
        let _ = tokio::time::timeout(PROBE_TIMEOUT, collect).await;

        let output = String::from_utf8_lossy(&output);
        if remote::probe_answered_by_cmd(&output) {
            return None;
        }
        remote::parse_probe(&output)
    }

    pub async fn open_pty(
        &self,
        term: &str,
        cols: u32,
        rows: u32,
        width: u32,
        height: u32,
    ) -> Result<SshPty> {
        // Open the real session channel and request the PTY before probing.
        // The probe needs a channel of its own, and a server with a small
        // MaxSessions (or a pooled connection whose slots other panes already
        // use) may refuse it; because the PTY channel is already open by then,
        // that costs the integration, never the session. Opening the probe
        // afterwards keeps its asynchronous close off the path of the PTY
        // channel open, which a probe-first order could race.
        let channel = self.open_session_channel().await?;
        let mut guard = PendingChannel(Some(channel));
        let Some(channel) = guard.0.as_mut() else {
            bail!("pending SSH channel is unavailable");
        };
        channel
            .request_pty(true, term, cols, rows, width, height, &[])
            .await?;
        let mut pending = VecDeque::new();
        wait_success(channel, &mut pending)
            .await
            .context("SSH PTY request rejected")?;

        // Identify the far shell on its own channel. A host that does not
        // answer, or whose shell has no hook to carry the integration, is left
        // with the plain shell request it had before.
        let probed = self.probe_remote_shell().await;

        // The bootstrap moves the session into the user's shell with the
        // integration staged, all inside the exec request, so nothing is typed
        // at a prompt. Metroterm does not track the far host's cwd yet, so the
        // optional start directory is not supplied.
        let bootstrap = probed
            .as_ref()
            .map(|(shell, path)| remote::bootstrap_command(*shell, path, None));
        if let Err(error) = start_shell(channel, bootstrap.as_deref(), &mut pending).await {
            // Only a bootstrap has a fallback: a bare shell request that failed
            // has nowhere left to go. A server that refuses exec usually leaves
            // the channel open, so retrying with a plain shell keeps the session
            // usable; if the channel is gone the retry fails and that error is
            // what surfaces.
            if bootstrap.is_none() {
                return Err(error);
            }
            start_shell(channel, None, &mut pending).await?;
        }

        Ok(SshPty {
            channel: guard.0.take(),
            pending,
            closed: std::sync::atomic::AtomicBool::new(false),
        })
    }
    pub async fn disconnect(&self) -> Result<()> {
        self.handle
            .disconnect(russh::Disconnect::ByApplication, "Session closed", "en")
            .await?;
        Ok(())
    }
}

/// Sends the shell request and waits for the server's confirmation. `Some`
/// carries a bootstrap to exec; `None` is a bare interactive shell request.
async fn start_shell(
    channel: &mut Channel<client::Msg>,
    bootstrap: Option<&str>,
    pending: &mut VecDeque<ChannelMsg>,
) -> Result<()> {
    if let Some(script) = bootstrap {
        channel.exec(true, script).await?;
        wait_success(channel, pending)
            .await
            .context("SSH bootstrap request rejected")
    } else {
        channel.request_shell(true).await?;
        wait_success(channel, pending)
            .await
            .context("SSH shell request rejected")
    }
}

async fn wait_success(
    channel: &mut Channel<client::Msg>,
    pending: &mut VecDeque<ChannelMsg>,
) -> Result<()> {
    tokio::time::timeout(REQUEST_TIMEOUT, async {
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => return Ok(()),
                Some(ChannelMsg::Failure | ChannelMsg::Close | ChannelMsg::Eof) | None => {
                    bail!("Server rejected or closed the SSH channel")
                }
                Some(message) => {
                    // Preserve output arriving before a request reply, while bounding
                    // memory if an untrusted server sends an excessive stream.
                    let bytes: usize = pending
                        .iter()
                        .map(|msg| match msg {
                            ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                                data.len()
                            }
                            _ => 0,
                        })
                        .sum();
                    let new_bytes = match &message {
                        ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                            data.len()
                        }
                        _ => 0,
                    };
                    if pending.len() >= 128 || bytes.saturating_add(new_bytes) > 1024 * 1024 {
                        bail!("Excessive data before SSH channel confirmation");
                    }
                    pending.push_back(message);
                }
            }
        }
    })
    .await
    .context("SSH channel request timed out")?
}

// A cancelled or rejected PTY setup must not strand a channel on a shared
// connection. The actual async close is scheduled without blocking Drop.
struct PendingChannel(Option<Channel<client::Msg>>);
impl Drop for PendingChannel {
    fn drop(&mut self) {
        if let (Some(channel), Ok(runtime)) = (self.0.take(), tokio::runtime::Handle::try_current())
        {
            runtime.spawn(async move {
                let _ = tokio::time::timeout(REQUEST_TIMEOUT, channel.close()).await;
            });
        }
    }
}

pub struct SshPty {
    channel: Option<Channel<client::Msg>>,
    pending: VecDeque<ChannelMsg>,
    closed: std::sync::atomic::AtomicBool,
}
impl SshPty {
    pub(super) fn into_parts(
        mut self,
    ) -> Result<(
        russh::ChannelReadHalf,
        russh::ChannelWriteHalf<client::Msg>,
        VecDeque<ChannelMsg>,
    )> {
        let Some(channel) = self.channel.take() else {
            bail!("SSH channel is not live");
        };
        let (read, write) = channel.split();
        Ok((read, write, std::mem::take(&mut self.pending)))
    }
    pub async fn send(&self, bytes: &[u8]) -> Result<()> {
        let Some(channel) = self.channel.as_ref() else {
            bail!("SSH channel is not live");
        };
        channel.data(bytes).await?;
        Ok(())
    }
    pub async fn resize(&self, cols: u32, rows: u32, width: u32, height: u32) -> Result<()> {
        let Some(channel) = self.channel.as_ref() else {
            bail!("SSH channel is not live");
        };
        channel.window_change(cols, rows, width, height).await?;
        Ok(())
    }
    pub async fn wait(&mut self) -> Option<ChannelMsg> {
        let message = if let Some(message) = self.pending.pop_front() {
            Some(message)
        } else {
            let Some(channel) = self.channel.as_mut() else {
                // 通道已不可用：按 EOF 处理，交由调用方收尾。
                return None;
            };
            channel.wait().await
        };
        if matches!(message, None | Some(ChannelMsg::Close)) {
            self.closed
                .store(true, std::sync::atomic::Ordering::Release);
        }
        message
    }
    pub async fn close(&self) -> Result<()> {
        let Some(channel) = self.channel.as_ref() else {
            bail!("SSH channel is not live");
        };
        channel.close().await?;
        self.closed
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }
}

impl Drop for SshPty {
    fn drop(&mut self) {
        // Reuse the setup guard to close a completed channel that was never split.
        if !self.closed.load(std::sync::atomic::Ordering::Acquire) {
            drop(PendingChannel(self.channel.take()));
        }
    }
}
