//! Desktop SSH transport: bounded PTY channels with authenticated connection reuse.
use crate::{
    ConnectionProfile, CredentialNotice, SessionAuthEndpoint, SessionAuthPromptKind,
    SessionHostKeyPrompt, SessionPasswordAnswer, SessionPasswordPrompt, SshAuthPreference,
    WorkerByteEvent,
    credential_store::{self, Action as StoreAction, Outcome as StoreOutcome, PasswordSlot},
    ssh::{HostKeyPrompt, SshConnection},
    ssh_pool::{self, PoolKey, SharedConnection},
};
use async_channel::{Receiver, Sender};
use russh::ChannelMsg;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use term_vt::TerminalGridSize;

const QUEUE_LEN: usize = 64;
const MAX_WRITE: usize = 64 * 1024;
enum Command {
    Data(Vec<u8>),
    Resize(TerminalGridSize),
}
pub(super) struct SshTransport {
    tx: Sender<Command>,
    cancelled: Arc<AtomicBool>,
    stop: tokio::sync::watch::Sender<bool>,
}
impl SshTransport {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn start(
        profile: &ConnectionProfile,
        size: TerminalGridSize,
        generation: u64,
        events: Sender<WorkerByteEvent>,
        prompts: Sender<SessionHostKeyPrompt>,
        password_prompts: Sender<SessionPasswordPrompt>,
        epoch: u64,
        owner: Arc<AtomicU64>,
        initial_password: Option<zeroize::Zeroizing<String>>,
        jump_passwords: Vec<crate::SshJumpPassword>,
    ) -> anyhow::Result<Self> {
        let parent = dirs::home_dir()
            .ok_or_else(|| anyhow::anyhow!("Cannot locate the SSH trust directory"))?
            .join(".metroterm");
        std::fs::create_dir_all(&parent)?;
        let trust = parent.join("ssh");
        let pool_key = PoolKey::new(profile, &trust);
        let runtime = ssh_pool::runtime()?;
        let (tx, rx) = async_channel::bounded(QUEUE_LEN);
        let (stop, stop_rx) = tokio::sync::watch::channel(false);
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancelled_worker = cancelled.clone();
        let host = profile.host.clone();
        let port = profile.port;
        let username = profile.username.clone();
        let preference = profile.ssh_auth;
        let term = profile.term_name().to_owned();
        // 在移入 worker 前取出 profile 中需要的字段。
        let proxy = profile.proxy.clone();
        let proxy_username = profile.proxy_username.clone();
        let global_proxy_credential_id = if profile.use_global_proxy {
            profile.global_proxy_credential_id.clone()
        } else {
            None
        };
        let session_proxy_credential_id = if profile.use_global_proxy {
            None
        } else {
            profile.proxy_credential_id.clone()
        };
        let jumps = profile.ssh_jumps.clone();
        let identity_file = profile.ssh_identity_file.clone();
        let remember_password = profile.ssh_remember_password;
        runtime.spawn(async move {
            // panic 隔离：worker 内部 panic 只影响本任务，绝不能留下「界面显示在线、
            // 实际已死」的僵尸会话。用内层 task 承载 run()，其 JoinError 即代表 panic，
            // 捕获后向状态机上报 SshError，使其收敛为 Disconnected。
            let panic_events = events.clone();
            let panic_generation = generation;
            let handle = tokio::spawn(run(
                host,
                port,
                username,
                preference,
                term,
                proxy,
                proxy_username,
                global_proxy_credential_id,
                session_proxy_credential_id,
                jumps,
                identity_file,
                remember_password,
                size,
                generation,
                trust,
                pool_key,
                prompts,
                password_prompts,
                epoch,
                owner,
                events,
                rx,
                stop_rx,
                cancelled_worker,
                initial_password,
                jump_passwords,
            ));
            if let Err(_error) = handle.await {
                // 错误详情通过 SshError 事件交给状态机与界面展示。
                let _ = panic_events.try_send(WorkerByteEvent::SshError(
                    panic_generation,
                    "SSH worker panicked".to_owned(),
                ));
            }
        });
        Ok(Self {
            tx,
            cancelled,
            stop,
        })
    }
    pub(super) fn send(&self, bytes: &[u8]) -> Result<(), &'static str> {
        if bytes.len() > MAX_WRITE {
            return Err("SSH input exceeds 64 KiB; nothing was sent.");
        }
        self.tx
            .try_send(Command::Data(bytes.to_vec()))
            .map_err(|e| match e {
                async_channel::TrySendError::Full(_) => {
                    "SSH input queue is full; nothing was sent."
                }
                async_channel::TrySendError::Closed(_) => {
                    "SSH channel is closed; nothing was sent."
                }
            })
    }
    pub(super) fn resize(&self, size: TerminalGridSize) -> anyhow::Result<()> {
        self.tx
            .try_send(Command::Resize(size))
            .map_err(|_| anyhow::anyhow!("SSH channel queue is full or closed"))?;
        Ok(())
    }
}
impl Drop for SshTransport {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        let _ = self.stop.send(true);
        self.tx.close();
    }
}

async fn request_auth(
    prompts: &Sender<SessionPasswordPrompt>,
    attempt: u8,
    kind: SessionAuthPromptKind,
    notice: Option<CredentialNotice>,
    epoch: u64,
    owner: &Arc<AtomicU64>,
    endpoint: Option<&SessionAuthEndpoint>,
) -> anyhow::Result<SessionPasswordAnswer> {
    request_auth_with_remember(
        prompts, attempt, kind, notice, epoch, owner, endpoint, false,
    )
    .await
}

/// Like `request_auth`, but records whether the saved profile asks to remember
/// a successful password. Only password prompts act on it.
#[allow(clippy::too_many_arguments)]
async fn request_auth_with_remember(
    prompts: &Sender<SessionPasswordPrompt>,
    attempt: u8,
    kind: SessionAuthPromptKind,
    notice: Option<CredentialNotice>,
    epoch: u64,
    owner: &Arc<AtomicU64>,
    endpoint: Option<&SessionAuthEndpoint>,
    remember_password: bool,
) -> anyhow::Result<SessionPasswordAnswer> {
    let (answer, response) = async_channel::bounded(1);
    prompts
        .try_send(SessionPasswordPrompt {
            endpoint: endpoint.cloned(),
            attempt,
            kind,
            notice,
            answer,
            epoch,
            owner: owner.clone(),
            remember_password,
        })
        .map_err(|_| anyhow::anyhow!("No available SSH authentication prompt"))?;
    response
        .recv()
        .await
        .map_err(|_| anyhow::anyhow!("SSH authentication cancelled"))
}

fn safe_server_text(text: &str, limit: usize) -> String {
    text.chars()
        .filter(|ch| !ch.is_control())
        .take(limit)
        .collect()
}

fn supports_next_factor(methods: &russh::MethodSet) -> bool {
    [
        russh::MethodKind::Password,
        russh::MethodKind::KeyboardInteractive,
        russh::MethodKind::PublicKey,
    ]
    .iter()
    .any(|method| methods.contains(method))
}

fn next_factor_notice(methods: &russh::MethodSet) -> CredentialNotice {
    CredentialNotice::NextFactor {
        password: methods.contains(&russh::MethodKind::Password),
        keyboard: methods.contains(&russh::MethodKind::KeyboardInteractive),
        public_key: methods.contains(&russh::MethodKind::PublicKey),
    }
}

async fn keyboard_auth(
    session: &mut SshConnection,
    username: &str,
    prompts: &Sender<SessionPasswordPrompt>,
    attempt: u8,
    epoch: u64,
    owner: &Arc<AtomicU64>,
    endpoint: &SessionAuthEndpoint,
) -> anyhow::Result<russh::client::AuthResult> {
    use russh::client::{AuthResult, KeyboardInteractiveAuthResponse as Response};
    let mut response = session.keyboard_start(username).await?;
    for _ in 0..32 {
        match response {
            Response::Success => return Ok(AuthResult::Success),
            Response::Failure {
                remaining_methods,
                partial_success,
            } => {
                return Ok(AuthResult::Failure {
                    remaining_methods,
                    partial_success,
                });
            }
            Response::InfoRequest {
                name,
                instructions,
                prompts: questions,
            } => {
                if questions.len() > 16 {
                    anyhow::bail!("Too many SSH authentication questions");
                }
                let count = questions.len();
                let name = safe_server_text(&name, 128);
                let instructions = safe_server_text(&instructions, 512);
                let mut values = Vec::with_capacity(count);
                for (index, question) in questions.into_iter().enumerate() {
                    let kind = SessionAuthPromptKind::KeyboardInteractive {
                        name: name.clone(),
                        instructions: instructions.clone(),
                        question: safe_server_text(&question.prompt, 256),
                        echo: question.echo,
                        index: index + 1,
                        total: count,
                    };
                    match request_auth(prompts, attempt, kind, None, epoch, owner, Some(endpoint))
                        .await?
                    {
                        SessionPasswordAnswer::Secret { value, .. } => values.push(value),
                        SessionPasswordAnswer::KeyboardInteractive
                        | SessionPasswordAnswer::PrivateKey
                        | SessionPasswordAnswer::UsePassword
                        | SessionPasswordAnswer::UseStored
                        | SessionPasswordAnswer::ForgetStored => {
                            anyhow::bail!("Invalid SSH authentication response")
                        }
                    }
                }
                response = session
                    .keyboard_respond(values.iter().map(|s| s.to_string()).collect())
                    .await?;
            }
        }
    }
    anyhow::bail!("Too many SSH authentication rounds")
}

async fn emit(
    events: &Sender<WorkerByteEvent>,
    stop: &mut tokio::sync::watch::Receiver<bool>,
    ev: WorkerByteEvent,
) -> bool {
    tokio::select! { r = events.send(ev) => r.is_ok(), _ = stop.changed() => false }
}
#[allow(clippy::too_many_arguments)]
async fn authenticate_connection(
    mut session: SshConnection,
    host: String,
    port: u16,
    username: String,
    preference: SshAuthPreference,
    identity_file: Option<String>,
    remember_password: bool,
    password_prompts: Sender<SessionPasswordPrompt>,
    epoch: u64,
    owner: Arc<AtomicU64>,
    events: Sender<WorkerByteEvent>,
    generation: u64,
    mut notice_stop: tokio::sync::watch::Receiver<bool>,
    initial_password: Option<zeroize::Zeroizing<String>>,
) -> anyhow::Result<SshConnection> {
    use russh::client::AuthResult;
    let endpoint = SessionAuthEndpoint {
        host: host.clone(),
        port,
        username: username.clone(),
    };
    // Agent is optional. Stop trying keys as soon as a factor succeeds.
    #[cfg(any(unix, windows))]
    let initial = if matches!(
        preference,
        SshAuthPreference::Auto | SshAuthPreference::Agent
    ) {
        match session.agent_result(&username).await {
            Ok(result) => result,
            Err(error) if preference == SshAuthPreference::Agent => {
                return Err(error.context("SSH agent authentication unavailable"));
            }
            Err(_) => None,
        }
    } else {
        None
    };
    #[cfg(not(any(unix, windows)))]
    let initial: Option<AuthResult> = {
        if preference == SshAuthPreference::Agent {
            anyhow::bail!("SSH agent authentication is unavailable on this platform");
        }
        None
    };
    if preference == SshAuthPreference::Agent
        && !matches!(
            initial,
            Some(
                AuthResult::Success
                    | AuthResult::Failure {
                        partial_success: true,
                        ..
                    }
            )
        )
    {
        anyhow::bail!("SSH agent did not authenticate; no fallback was requested");
    }
    let mut accepted = matches!(initial, Some(AuthResult::Success));
    let slot = PasswordSlot::new(&host, port, &username, session.server_fingerprint());
    let mut pending_save: Option<zeroize::Zeroizing<String>> = None;
    let mut attempt = 1;
    let mut progress = 0u8;
    let mut notice = None;
    let mut remaining = match initial {
        Some(AuthResult::Failure {
            partial_success: true,
            remaining_methods,
        }) => Some(remaining_methods),
        _ => None,
    };
    if let Some(methods) = &remaining {
        if !supports_next_factor(methods) {
            anyhow::bail!("SSH server did not provide a usable next authentication factor");
        }
        notice = Some(next_factor_notice(methods));
    }
    let mut preferred_reply = match preference {
        SshAuthPreference::Auto if identity_file.as_ref().is_some_and(|path| !path.is_empty()) => {
            Some(SessionPasswordAnswer::PrivateKey)
        }
        SshAuthPreference::PrivateKey => Some(SessionPasswordAnswer::PrivateKey),
        SshAuthPreference::KeyboardInteractive => Some(SessionPasswordAnswer::KeyboardInteractive),
        _ => None,
    };
    // A password typed in the connection form answers the first password prompt
    // directly, so the dialog does not reopen for a value the user just entered.
    let mut initial_password = initial_password;
    while !accepted && attempt <= 5 {
        let reply = if let Some(reply) = preferred_reply.take() {
            reply
        } else if let Some(value) = initial_password.take().filter(|_| attempt == 1) {
            SessionPasswordAnswer::Secret {
                value,
                remember: remember_password,
            }
        } else {
            // The saved "remember password" preference only pre-checks the
            // prompt; the user still chooses whether to store the secret.
            request_auth_with_remember(
                &password_prompts,
                attempt,
                SessionAuthPromptKind::Password,
                notice.take(),
                epoch,
                &owner,
                Some(&endpoint),
                remember_password,
            )
            .await?
        };
        let method = match &reply {
            SessionPasswordAnswer::Secret { .. } | SessionPasswordAnswer::UseStored => {
                Some(russh::MethodKind::Password)
            }
            SessionPasswordAnswer::KeyboardInteractive => {
                Some(russh::MethodKind::KeyboardInteractive)
            }
            SessionPasswordAnswer::PrivateKey => Some(russh::MethodKind::PublicKey),
            SessionPasswordAnswer::ForgetStored | SessionPasswordAnswer::UsePassword => None,
        };
        if let (Some(method), Some(allowed)) = (method, &remaining) {
            if !allowed.contains(&method) {
                notice = Some(next_factor_notice(allowed));
                continue;
            }
        }
        let mut candidate_save = None;
        let mut stored = false;
        let result = match reply {
            SessionPasswordAnswer::Secret { value, remember } => {
                let result = session
                    .password_result(&username, value.to_string())
                    .await?;
                if remember
                    && (result.success()
                        || matches!(
                            result,
                            AuthResult::Failure {
                                partial_success: true,
                                ..
                            }
                        ))
                {
                    candidate_save = Some(value);
                }
                result
            }
            SessionPasswordAnswer::UseStored => {
                match credential_store::call(slot.clone(), StoreAction::Read, owner.clone(), epoch)
                    .await
                {
                    Ok(StoreOutcome::Read(Some(value))) => {
                        stored = true;
                        session
                            .password_result(&username, value.to_string())
                            .await?
                    }
                    Ok(StoreOutcome::Read(None)) => {
                        notice = Some(CredentialNotice::NotFound);
                        continue;
                    }
                    _ => {
                        notice = Some(CredentialNotice::Unavailable);
                        continue;
                    }
                }
            }
            SessionPasswordAnswer::ForgetStored => {
                notice = Some(
                    if credential_store::call(
                        slot.clone(),
                        StoreAction::Delete,
                        owner.clone(),
                        epoch,
                    )
                    .await
                    .is_ok()
                    {
                        CredentialNotice::Deleted
                    } else {
                        CredentialNotice::Unavailable
                    },
                );
                continue;
            }
            SessionPasswordAnswer::UsePassword => {
                // Only key prompts offer the switch; re-ask for the method.
                progress += 1;
                if progress > 16 {
                    anyhow::bail!("Too many SSH authentication switches");
                }
                continue;
            }
            SessionPasswordAnswer::KeyboardInteractive => {
                keyboard_auth(
                    &mut session,
                    &username,
                    &password_prompts,
                    attempt,
                    epoch,
                    &owner,
                    &endpoint,
                )
                .await?
            }
            SessionPasswordAnswer::PrivateKey => {
                let path = if let Some(path) = identity_file.as_ref().filter(|p| !p.is_empty()) {
                    zeroize::Zeroizing::new(path.clone())
                } else {
                    match request_auth(
                        &password_prompts,
                        attempt,
                        SessionAuthPromptKind::PrivateKeyPath,
                        None,
                        epoch,
                        &owner,
                        Some(&endpoint),
                    )
                    .await?
                    {
                        SessionPasswordAnswer::Secret { value, .. } => value,
                        // The user switched back to password in the prompt window:
                        // re-ask for the method instead of failing the connection.
                        // This is not a failed attempt, so `attempt` is unchanged.
                        SessionPasswordAnswer::UsePassword => {
                            progress += 1;
                            if progress > 16 {
                                anyhow::bail!("Too many SSH authentication switches");
                            }
                            continue;
                        }
                        _ => anyhow::bail!("Invalid SSH authentication response"),
                    }
                };
                let passphrase = match request_auth(
                    &password_prompts,
                    attempt,
                    SessionAuthPromptKind::PrivateKeyPassphrase,
                    None,
                    epoch,
                    &owner,
                    Some(&endpoint),
                )
                .await?
                {
                    SessionPasswordAnswer::Secret { value, .. } => value,
                    SessionPasswordAnswer::UsePassword => {
                        progress += 1;
                        if progress > 16 {
                            anyhow::bail!("Too many SSH authentication switches");
                        }
                        continue;
                    }
                    _ => anyhow::bail!("Invalid SSH authentication response"),
                };
                let key_path = if path.as_str() == "~" {
                    dirs::home_dir()
                        .ok_or_else(|| anyhow::anyhow!("Cannot locate the home directory"))?
                } else if let Some(rest) = path.strip_prefix("~/") {
                    dirs::home_dir()
                        .ok_or_else(|| anyhow::anyhow!("Cannot locate the home directory"))?
                        .join(rest)
                } else {
                    std::path::PathBuf::from(path.as_str())
                };
                match session
                    .private_key_result(
                        &username,
                        &key_path,
                        (!passphrase.is_empty()).then_some(passphrase.as_str()),
                    )
                    .await
                {
                    Ok(result) => result,
                    Err(_) => {
                        attempt += 1;
                        continue;
                    }
                }
            }
        };
        if candidate_save.is_some() {
            pending_save = candidate_save;
        }
        match result {
            AuthResult::Success => accepted = true,
            AuthResult::Failure {
                partial_success: true,
                remaining_methods,
            } => {
                progress += 1;
                if progress > 16 || !supports_next_factor(&remaining_methods) {
                    anyhow::bail!("SSH server did not provide a usable next authentication factor");
                }
                notice = Some(next_factor_notice(&remaining_methods));
                remaining = Some(remaining_methods);
                attempt = 1;
            }
            AuthResult::Failure {
                partial_success: false,
                remaining_methods,
            } => {
                if stored {
                    notice = Some(CredentialNotice::Rejected);
                }
                if remaining.is_some() && !remaining_methods.is_empty() {
                    remaining = Some(remaining_methods);
                }
                attempt += 1;
            }
        }
    }
    if !accepted {
        anyhow::bail!("SSH authentication failed after five attempts");
    }
    if let Some(value) = pending_save {
        let result =
            credential_store::call(slot, StoreAction::Save(value), owner.clone(), epoch).await;
        if result.is_err() {
            let _ = emit(
                &events,
                &mut notice_stop,
                WorkerByteEvent::SshNotice(
                    generation,
                    "Could not confirm password was saved; check the system credential store.",
                ),
            )
            .await;
        }
    }
    Ok(session)
}

/// Remove and return the typed password matching one hop endpoint. Hosts are
/// compared case-insensitively so `Jump.Example` and `jump.example` agree.
fn take_jump_password(
    passwords: &mut Vec<crate::SshJumpPassword>,
    host: &str,
    port: u16,
    username: &str,
) -> Option<zeroize::Zeroizing<String>> {
    let index = passwords.iter().position(|entry| {
        entry.port == port
            && entry.host.eq_ignore_ascii_case(host.trim())
            && entry.username == username
    })?;
    Some(passwords.swap_remove(index).password)
}

#[allow(clippy::too_many_arguments)]
async fn run(
    host: String,
    port: u16,
    username: String,
    preference: SshAuthPreference,
    term: String,
    proxy: crate::ProxySpec,
    proxy_username: Option<String>,
    global_proxy_credential_id: Option<String>,
    session_proxy_credential_id: Option<String>,
    jumps: Vec<crate::SshJump>,
    identity_file: Option<String>,
    remember_password: bool,
    size: TerminalGridSize,
    generation: u64,
    trust: std::path::PathBuf,
    pool_key: PoolKey,
    prompts: Sender<SessionHostKeyPrompt>,
    password_prompts: Sender<SessionPasswordPrompt>,
    epoch: u64,
    owner: Arc<AtomicU64>,
    events: Sender<WorkerByteEvent>,
    commands: Receiver<Command>,
    mut stop: tokio::sync::watch::Receiver<bool>,
    cancelled: Arc<AtomicBool>,
    mut initial_password: Option<zeroize::Zeroizing<String>>,
    mut jump_passwords: Vec<crate::SshJumpPassword>,
) {
    let (prompt_tx, prompt_rx) = async_channel::bounded::<HostKeyPrompt>(1);
    let mut prompt_stop = stop.clone();
    let prompt_owner = owner.clone();
    let forward = tokio::spawn(async move {
        loop {
            let prompt = tokio::select! { p = prompt_rx.recv() => match p { Ok(p) => p, Err(_) => break }, _ = prompt_stop.changed() => break };
            let stamped = SessionHostKeyPrompt {
                identity: prompt.identity,
                answer: prompt.answer,
                epoch,
                owner: prompt_owner.clone(),
            };
            if prompts.try_send(stamped).is_err() {
                break;
            }
        }
    });
    let notice_stop = stop.clone();
    let connect = async {
        if username.trim().is_empty() {
            anyhow::bail!("SSH username is required");
        }
        if let Some(shared) = ssh_pool::get(&pool_key, &cancelled, &owner, epoch) {
            let pty = shared
                .connection()
                .open_pty(
                    &term,
                    size.cols.into(),
                    size.rows.into(),
                    u32::from(size.cols) * u32::from(size.cell_width_px),
                    u32::from(size.rows) * u32::from(size.cell_height_px),
                )
                .await?;
            return Ok::<_, anyhow::Error>((shared, pty));
        }
        let proxy_credentials = if let Some(proxy_user) = proxy_username {
            let proxy_host = match &proxy {
                crate::ProxySpec::Socks5 { host, port }
                | crate::ProxySpec::HttpConnect { host, port } => format!("{host}:{port}"),
                crate::ProxySpec::None => anyhow::bail!("Proxy authentication requires a proxy"),
            };
            if proxy_user.is_empty()
                || proxy_user.len() > 255
                || proxy_user.chars().any(char::is_control)
            {
                anyhow::bail!("Invalid proxy username");
            }
            let stored = match (
                global_proxy_credential_id.as_deref(),
                session_proxy_credential_id.as_deref(),
            ) {
                (Some(id), _) => Some((crate::proxy::ProxyScope::Global, id)),
                (None, Some(id)) => Some((crate::proxy::ProxyScope::Session, id)),
                (None, None) => None,
            };
            if let Some((scope, id)) = stored {
                let value = crate::proxy::read_password_async(
                    scope,
                    &proxy,
                    &proxy_user,
                    id,
                    owner.clone(),
                    epoch,
                )
                .await?;
                Some(crate::proxy::ProxyCredentials::from_secret(
                    proxy_user, value,
                ))
            } else {
                let answer = request_auth(
                    &password_prompts,
                    1,
                    SessionAuthPromptKind::ProxyPassword {
                        proxy_host,
                        username: proxy_user.clone(),
                    },
                    None,
                    epoch,
                    &owner,
                    None,
                )
                .await?;
                match answer {
                    SessionPasswordAnswer::Secret {
                        value,
                        remember: false,
                    } => Some(crate::proxy::ProxyCredentials::from_secret(
                        proxy_user, value,
                    )),
                    _ => anyhow::bail!("Invalid proxy authentication response"),
                }
            }
        } else {
            None
        };
        // The first hop uses the configured proxy. Later SSH handshakes run over
        // authenticated direct-tcpip channels and independently verify host keys.
        let mut route = jumps;
        route.push(crate::SshJump {
            host: host.clone(),
            port,
            username: username.clone(),
            auth: preference,
            identity_file: identity_file.clone(),
            remember_password,
            from_profile: false,
        });
        let first = route.remove(0);
        // Each hop uses its own identity file and remember preference; the final
        // hop falls back to the session's settings when it has none of its own.
        let first_identity = first
            .identity_file
            .clone()
            .filter(|path| !path.is_empty())
            .or_else(|| route.is_empty().then(|| identity_file.clone()).flatten());
        let mut session = SshConnection::connect_via_proxy(
            &first.host,
            first.port,
            trust.clone(),
            prompt_tx.clone(),
            proxy,
            proxy_credentials,
            cancelled.clone(),
        )
        .await?;
        let mut final_initial_password = initial_password.take();
        let first_initial_password = take_jump_password(
            &mut jump_passwords,
            &first.host,
            first.port,
            &first.username,
        )
        .or_else(|| {
            route
                .is_empty()
                .then(|| final_initial_password.take())
                .flatten()
        });
        session = authenticate_connection(
            session,
            first.host,
            first.port,
            first.username,
            first.auth,
            first_identity,
            first.remember_password,
            password_prompts.clone(),
            epoch,
            owner.clone(),
            events.clone(),
            generation,
            notice_stop.clone(),
            first_initial_password,
        )
        .await?;
        let mut parents = Vec::with_capacity(route.len());
        let route_len = route.len();
        for (index, hop) in route.into_iter().enumerate() {
            let channel = session.open_direct_tcpip(&hop.host, hop.port).await?;
            parents.push(session);
            session = SshConnection::connect_via_channel(
                &hop.host,
                hop.port,
                trust.clone(),
                prompt_tx.clone(),
                channel,
            )
            .await?;
            let hop_identity = hop
                .identity_file
                .clone()
                .filter(|path| !path.is_empty())
                .or_else(|| {
                    (index + 1 == route_len)
                        .then(|| identity_file.clone())
                        .flatten()
                });
            let hop_initial_password =
                take_jump_password(&mut jump_passwords, &hop.host, hop.port, &hop.username)
                    .or_else(|| {
                        (index + 1 == route_len)
                            .then(|| final_initial_password.take())
                            .flatten()
                    });
            session = authenticate_connection(
                session,
                hop.host,
                hop.port,
                hop.username,
                hop.auth,
                hop_identity,
                hop.remember_password,
                password_prompts.clone(),
                epoch,
                owner.clone(),
                events.clone(),
                generation,
                notice_stop.clone(),
                hop_initial_password,
            )
            .await?;
        }
        {
            let pty = session
                .open_pty(
                    &term,
                    size.cols.into(),
                    size.rows.into(),
                    u32::from(size.cols) * u32::from(size.cell_width_px),
                    u32::from(size.rows) * u32::from(size.cell_height_px),
                )
                .await?;
            let shared = SharedConnection::new(session, parents);
            ssh_pool::insert(pool_key, &shared, &cancelled, &owner, epoch);
            Ok::<_, anyhow::Error>((shared, pty))
        }
    };
    let result = tokio::select! { result = connect => result, _ = stop.changed() => return };
    forward.abort();
    let (_session, pty) = match result {
        Ok(result) => result,
        Err(error) => {
            emit(
                &events,
                &mut stop,
                WorkerByteEvent::SshError(generation, error.to_string()),
            )
            .await;
            return;
        }
    };
    if !emit(
        &events,
        &mut stop,
        WorkerByteEvent::SshConnected(generation),
    )
    .await
    {
        return;
    }
    let (mut read, write, pending) = match pty.into_parts() {
        Ok(parts) => parts,
        Err(error) => {
            emit(
                &events,
                &mut stop,
                WorkerByteEvent::SshError(generation, error.to_string()),
            )
            .await;
            return;
        }
    };
    let mut writer_stop = stop.clone();
    let (writer_shutdown, mut writer_shutdown_rx) = tokio::sync::watch::channel(false);
    let writer_events = events.clone();
    let mut writer = tokio::spawn(async move {
        loop {
            let cmd = tokio::select! { result = commands.recv() => match result { Ok(cmd) => cmd, Err(_) => break }, _ = writer_stop.changed() => break, _ = writer_shutdown_rx.changed() => break };
            let result = tokio::select! {
                result = async { match cmd {
                    Command::Data(bytes) => write.data(&bytes[..]).await,
                    Command::Resize(size) => write.window_change(size.cols.into(), size.rows.into(), u32::from(size.cols)*u32::from(size.cell_width_px), u32::from(size.rows)*u32::from(size.cell_height_px)).await,
                }} => result,
                _ = writer_stop.changed() => break,
                _ = writer_shutdown_rx.changed() => break,
            };
            if let Err(error) = result {
                emit(
                    &writer_events,
                    &mut writer_stop,
                    WorkerByteEvent::SshError(generation, error.to_string()),
                )
                .await;
                break;
            }
        }
        // A tab owns its channel, never the entire shared SSH connection.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), write.close()).await;
    });
    let mut pending = pending;
    loop {
        let msg = if let Some(msg) = pending.pop_front() {
            Some(msg)
        } else {
            tokio::select! { result = read.wait() => result, _ = stop.changed() => break }
        };
        match msg {
            Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                if !emit(
                    &events,
                    &mut stop,
                    WorkerByteEvent::PtyOutput(generation, data.to_vec()),
                )
                .await
                {
                    break;
                }
            }
            Some(ChannelMsg::ExitStatus { .. } | ChannelMsg::Eof) => {}
            None | Some(ChannelMsg::Close) => {
                emit(&events, &mut stop, WorkerByteEvent::SshEof(generation)).await;
                break;
            }
            _ => {}
        }
    }
    let _ = writer_shutdown.send(true);
    if tokio::time::timeout(std::time::Duration::from_secs(3), &mut writer)
        .await
        .is_err()
    {
        writer.abort();
    }
    // The shared connection disconnects only when its final channel lease ends.
}

#[cfg(test)]
mod tests {
    use super::take_jump_password;
    use crate::SshJumpPassword;

    fn entry(host: &str, port: u16, user: &str, secret: &str) -> SshJumpPassword {
        SshJumpPassword {
            host: host.into(),
            port,
            username: user.into(),
            password: zeroize::Zeroizing::new(secret.into()),
        }
    }

    #[test]
    fn typed_hop_password_matches_endpoint_ignoring_host_case() {
        let mut list = vec![
            entry("jump.example", 22, "alice", "one"),
            entry("other.example", 2222, "bob", "two"),
        ];
        let got = take_jump_password(&mut list, "JUMP.example", 22, "alice").unwrap();
        assert_eq!(got.as_str(), "one");
        // The matched entry is consumed so it cannot answer a later hop.
        assert_eq!(list.len(), 1);
        assert!(take_jump_password(&mut list, "JUMP.example", 22, "alice").is_none());
        // Wrong port or user never matches.
        assert!(take_jump_password(&mut list, "other.example", 22, "bob").is_none());
        assert!(take_jump_password(&mut list, "other.example", 2222, "carol").is_none());
        assert_eq!(
            take_jump_password(&mut list, "other.example", 2222, "bob")
                .unwrap()
                .as_str(),
            "two"
        );
    }
}
