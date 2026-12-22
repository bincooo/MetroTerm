//! Session runtime: commands, events, the `TerminalSessionHandle` API, and worker state.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::thread;

use anyhow::{Context, Result};
use async_channel::{Receiver, Sender};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use term_theme::TerminalScheme;
use term_vt::{
    ScrollCommand, TerminalEmulator, TerminalGridSize, TerminalSnapshot, VtKeyInput, VtMouseInput,
};

use crate::domain::*;
use crate::transport::*;
use crate::{SharedSshLease, known_hosts, ssh_pool};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum SessionRuntimeState {
    #[default]
    Connecting = 0,
    Online = 1,
    Disconnected = 2,
    /// Peer closed its send side; this connection may still accept input.
    ReadClosed = 3,
}

// The authoritative status remains available even when the bounded event queue
// drops a notification. Only the worker transitions it; readers never guess.
pub(crate) struct SessionStatus {
    state: AtomicU8,
    pub(crate) online_epoch: AtomicU64,
}

impl SessionStatus {
    pub(crate) fn new() -> Self {
        Self {
            state: AtomicU8::new(SessionRuntimeState::Connecting as u8),
            online_epoch: AtomicU64::new(u64::MAX),
        }
    }

    pub(crate) fn get(&self) -> SessionRuntimeState {
        match self.state.load(Ordering::Acquire) {
            0 => SessionRuntimeState::Connecting,
            1 => SessionRuntimeState::Online,
            3 => SessionRuntimeState::ReadClosed,
            _ => SessionRuntimeState::Disconnected,
        }
    }

    pub(crate) fn set_online(&self, epoch: u64, events: &Sender<SessionEvent>) {
        self.online_epoch.store(epoch, Ordering::Release);
        self.set(SessionRuntimeState::Online, events);
    }

    pub(crate) fn set(&self, state: SessionRuntimeState, events: &Sender<SessionEvent>) {
        self.state.store(state as u8, Ordering::Release);
        let _ = events.try_send(SessionEvent::StateChanged(state));
    }
}

pub(crate) const COMMAND_QUEUE_LENGTH: usize = 512;
pub(crate) const INPUT_MAX_QUEUED: usize = 256;
pub(crate) const INPUT_MAX_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const INPUT_MAX_ITEM_BYTES: usize = 64 * 1024;

#[derive(Default)]
pub(crate) struct InputBudget {
    pub(crate) items: usize,
    pub(crate) bytes: usize,
}
impl InputBudget {
    pub(crate) fn reserve(&mut self, bytes: usize) -> bool {
        if bytes > INPUT_MAX_ITEM_BYTES
            || self.items >= INPUT_MAX_QUEUED
            || self.bytes.saturating_add(bytes) > INPUT_MAX_BYTES
        {
            return false;
        }
        self.items += 1;
        self.bytes += bytes;
        true
    }
    pub(crate) fn release(&mut self, bytes: usize) {
        self.items = self.items.saturating_sub(1);
        self.bytes = self.bytes.saturating_sub(bytes);
    }
}

#[derive(Debug)]
pub enum SessionCommand {
    WriteRaw(u64, Vec<u8>),
    Key(u64, VtKeyInput),
    Mouse(u64, VtMouseInput),
    Focus(u64, bool),
    Paste(u64, String),
    Resize(TerminalGridSize),
    Scroll(ScrollCommand),
    ApplyScheme(TerminalScheme),
    ClearScreen,
    ClearScrollback,
    CaptureAllSelection {
        reply: Sender<std::result::Result<(Arc<TerminalSnapshot>, String), String>>,
    },
    CaptureLogicalLine {
        expected: Arc<TerminalSnapshot>,
        row: u16,
        reply: Sender<std::result::Result<String, String>>,
    },
    NavigateSearch {
        older: bool,
    },
    CaptureRecent {
        epoch: u64,
        rows: usize,
        reply: Sender<std::result::Result<term_vt::RecentText, String>>,
    },
    ExportRetained {
        ansi: bool,
        reply: Sender<std::result::Result<String, String>>,
    },
    Reconnect(u64),
    Disconnect(u64),
    Shutdown,
}

impl SessionCommand {
    pub(crate) fn input_bytes(&self) -> Option<usize> {
        match self {
            Self::WriteRaw(_, bytes) => Some(bytes.len()),
            Self::Key(_, key) => Some(
                key.key
                    .len()
                    .saturating_add(key.text.as_ref().map_or(0, String::len)),
            ),
            Self::Mouse(_, _) | Self::Focus(_, _) => Some(0),
            Self::Paste(_, text) => Some(text.len()),
            _ => None,
        }
    }

    pub(crate) fn input_epoch(&self) -> Option<u64> {
        match self {
            Self::WriteRaw(epoch, _)
            | Self::Key(epoch, _)
            | Self::Mouse(epoch, _)
            | Self::Focus(epoch, _)
            | Self::Paste(epoch, _) => Some(*epoch),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum SessionEvent {
    FrameUpdated(u64),
    TitleChanged(String),
    CwdChanged(String),
    Bell,
    Error(String),
    ClipboardWrite(String),
    StateChanged(SessionRuntimeState),
    Exited(Option<u32>),
}

/// Answer to an unknown-host-key question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKeyDecision {
    Reject,
    /// Trust the key for this connection only; do not write `known_hosts`.
    AcceptOnce,
    /// Trust the key and persist it for later connections.
    AcceptAndSave,
}

/// Host identity question bound to a specific session lifecycle epoch.
pub struct SessionHostKeyPrompt {
    pub identity: known_hosts::HostIdentity,
    pub(crate) answer: Sender<HostKeyDecision>,
    pub(crate) epoch: u64,
    pub(crate) owner: Arc<AtomicU64>,
}

/// Text supplied by the server is untrusted and displayed as text, not terminal output.
#[derive(Debug)]
pub enum SessionAuthPromptKind {
    Password,
    ProxyPassword {
        proxy_host: String,
        username: String,
    },
    PrivateKeyPath,
    PrivateKeyPassphrase,
    KeyboardInteractive {
        name: String,
        instructions: String,
        question: String,
        echo: bool,
        index: usize,
        total: usize,
    },
}
pub(crate) enum SessionPasswordAnswer {
    Secret {
        value: zeroize::Zeroizing<String>,
        remember: bool,
    },
    UseStored,
    ForgetStored,
    KeyboardInteractive,
    PrivateKey,
    /// Abandon the in-progress private-key prompt and ask for the method again,
    /// so the prompt window can switch back to password authentication.
    UsePassword,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialNotice {
    NotFound,
    Unavailable,
    Deleted,
    Rejected,
    NextFactor {
        password: bool,
        keyboard: bool,
        public_key: bool,
    },
}
/// The SSH endpoint that is requesting authentication, independent of the final target.
#[derive(Clone, Debug)]
pub struct SessionAuthEndpoint {
    pub host: String,
    pub port: u16,
    pub username: String,
}
/// One ephemeral authentication request, bound to its session and generation.
pub struct SessionPasswordPrompt {
    pub endpoint: Option<SessionAuthEndpoint>,
    pub attempt: u8,
    pub notice: Option<CredentialNotice>,
    pub kind: SessionAuthPromptKind,
    /// Pre-check the prompt's "remember password" choice from the saved profile.
    /// The password is only stored if the user confirms at the prompt.
    pub remember_password: bool,
    pub(crate) answer: Sender<SessionPasswordAnswer>,
    pub(crate) epoch: u64,
    pub(crate) owner: Arc<AtomicU64>,
}

impl SessionPasswordPrompt {
    /// Whether this prompt is a private-key question that can be answered by
    /// switching back to password authentication. The worker then asks for the
    /// method again instead of failing the connection.
    #[must_use]
    pub fn accepts_password_switch(&self) -> bool {
        matches!(
            self.kind,
            SessionAuthPromptKind::PrivateKeyPath | SessionAuthPromptKind::PrivateKeyPassphrase
        )
    }
}

/// A snapshot of one live connection generation. Old leases cannot write to a
/// reconnected session; queued writes are checked again by the session worker.
#[derive(Clone)]
pub struct SessionInputLease {
    session: TerminalSessionHandle,
    epoch: u64,
}

impl SessionInputLease {
    #[must_use]
    pub fn is_current(&self) -> bool {
        self.session.is_alive()
            && self.session.input_epoch.load(Ordering::Acquire) == self.epoch
            && self.session.status.online_epoch.load(Ordering::Acquire) == self.epoch
    }
    /// Epoch of this lease, meaningful only while the owning session instance is unchanged.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.epoch
    }
    /// Confirm this lease refers to the exact same session instance, not merely the same epoch.
    #[must_use]
    pub fn belongs_to(&self, session: &TerminalSessionHandle) -> bool {
        Arc::ptr_eq(&self.session.input_epoch, &session.input_epoch)
    }
    /// Capture at most 2,000 newest physical rows and 48 KiB on the session worker.
    /// This is bound to the lease generation; dropping the receiver cancels queued work.
    pub fn capture_recent(
        &self,
        rows: usize,
    ) -> Receiver<std::result::Result<term_vt::RecentText, String>> {
        let (reply, rx) = async_channel::bounded(1);
        if !self.is_current() || !(1..=2_000).contains(&rows) {
            let _ = reply.try_send(Err("Session changed or invalid row count".into()));
        } else if let Err(error) = self.session.cmd_tx.try_send(SessionCommand::CaptureRecent {
            epoch: self.epoch,
            rows,
            reply,
        }) {
            let cmd = error.into_inner();
            if let SessionCommand::CaptureRecent { reply, .. } = cmd {
                let _ = reply.try_send(Err("Session command queue unavailable".into()));
            }
        }
        rx
    }
    /// Returns whether the chunk was accepted by the bounded input queue, not whether the peer consumed it.
    pub fn try_send_raw(&self, bytes: Vec<u8>) -> bool {
        self.is_current()
            && self
                .session
                .send_input(SessionCommand::WriteRaw(self.epoch, bytes))
    }
}

/// Thread-safe handle to a running `alacritty_terminal` terminal session.
///
/// # 锁序约定（新增代码必须遵守）
///
/// 本结构持有 5 个同步原语 + 1 个共享终端锁，任何时刻**不得嵌套持有多个锁**：
///
/// 1. `shared_term`（`term_vt::SharedTerm`，内部为 `FairMutex<Term>`）—— 终端网格与
///    回滚缓冲区。持有期间只做网格读写，不回调其它锁。
/// 2. `latest_frame`（`RwLock<Arc<TerminalSnapshot>>`）—— 只读快照，写端为 worker。
/// 3. `agent_status`（`RwLock<Option<AgentStatus>>`）—— agent 状态，只读快照。
/// 4. `input_budget`（`Mutex<InputBudget>`）—— 输入配额；守卫只在条件表达式内短暂存活。
/// 5. `lifecycle`（`Mutex<Option<SessionCommand>>`）—— 待办控制令；持有期间可 `try_send`，
///    但 `try_send` 不得反过来获取上述任何锁。
/// 6. `pending_search`（`Mutex<Option<String>>`）—— 搜索词。
///
/// 约定：先 `shared_term`，再 `latest_frame`/`agent_status`；`lifecycle` 与 `pending_search`
/// 互不嵌套。当前实现靠「从不嵌套」维持无死锁，修改时请勿引入交叉获取。
#[derive(Clone)]
pub struct TerminalSessionHandle {
    pub session_id: String,
    pub profile: ConnectionProfile,
    pub(crate) cmd_tx: Sender<SessionCommand>,
    pub(crate) event_rx: Receiver<SessionEvent>,
    pub(crate) ssh_prompts: Receiver<SessionHostKeyPrompt>,
    pub(crate) ssh_password_prompts: Receiver<SessionPasswordPrompt>,
    pub(crate) latest_frame: Arc<RwLock<Arc<TerminalSnapshot>>>,
    pub(crate) agent_status: Arc<RwLock<Option<term_agent::AgentStatus>>>,
    pub(crate) agent_viewed: Arc<AtomicBool>,
    pub(crate) agent_alert: Arc<AtomicU64>,
    pub(crate) status: Arc<SessionStatus>,
    #[cfg(any(target_os = "linux", test))]
    pub(crate) child_pid: Arc<AtomicU32>,
    pub(crate) input_budget: Arc<Mutex<InputBudget>>,
    pub(crate) input_error_pending: Arc<AtomicBool>,
    pub(crate) input_epoch: Arc<AtomicU64>,
    pub(crate) lifecycle: Arc<Mutex<Option<SessionCommand>>>,
    pub(crate) control_error_pending: Arc<AtomicBool>,
    pub(crate) pending_search: Arc<Mutex<Option<String>>>,
    pub(crate) shared_term: term_vt::SharedTerm,
}

impl TerminalSessionHandle {
    /// Spawns a live local PTY shell (or remote SSH/preview transport) backed by `TerminalEmulator`.
    /// Bounded default retained-line budget; see `spawn_with_scrollback`.
    pub const DEFAULT_SCROLLBACK_LINES: usize = 20_000;

    pub fn spawn(
        session_id: impl Into<String>,
        profile: ConnectionProfile,
        size: TerminalGridSize,
        scheme: TerminalScheme,
        spawn_real_pty: bool,
    ) -> Result<Self> {
        Self::spawn_with_scrollback(
            session_id,
            profile,
            size,
            scheme,
            spawn_real_pty,
            Self::DEFAULT_SCROLLBACK_LINES,
        )
    }

    /// Spawns a session with an explicit retained-scrollback budget in physical lines
    /// (clamped 1,000..=200,000). Applies to the new session only; existing sessions keep
    /// their current budget.
    pub fn spawn_with_scrollback(
        session_id: impl Into<String>,
        profile: ConnectionProfile,
        size: TerminalGridSize,
        scheme: TerminalScheme,
        spawn_real_pty: bool,
        max_scrollback: usize,
    ) -> Result<Self> {
        Self::spawn_with_initial_password(
            session_id,
            profile,
            size,
            scheme,
            spawn_real_pty,
            max_scrollback,
            None,
        )
    }

    /// Like [`Self::spawn_with_scrollback`], but supplies a password entered in
    /// the connection form for the first SSH password prompt. The secret is moved
    /// into the session worker, answered once, and never stored in the profile.
    pub fn spawn_with_initial_password(
        session_id: impl Into<String>,
        profile: ConnectionProfile,
        size: TerminalGridSize,
        scheme: TerminalScheme,
        spawn_real_pty: bool,
        max_scrollback: usize,
        initial_password: Option<zeroize::Zeroizing<String>>,
    ) -> Result<Self> {
        Self::spawn_with_credentials(
            session_id,
            profile,
            size,
            scheme,
            spawn_real_pty,
            max_scrollback,
            initial_password,
            Vec::new(),
        )
    }

    /// Like `Self::spawn_with_initial_password`, but also supplies passwords
    /// typed in the connection form for individual jump hops. Each is matched to
    /// its hop by endpoint and answers that hop's first password attempt; secrets
    /// live only in the worker and are never written to the profile.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_with_credentials(
        session_id: impl Into<String>,
        profile: ConnectionProfile,
        size: TerminalGridSize,
        scheme: TerminalScheme,
        spawn_real_pty: bool,
        max_scrollback: usize,
        initial_password: Option<zeroize::Zeroizing<String>>,
        jump_passwords: Vec<SshJumpPassword>,
    ) -> Result<Self> {
        let max_scrollback = max_scrollback.clamp(1_000, 200_000);
        let session_id = session_id.into();
        let (cmd_tx, cmd_rx) = async_channel::bounded::<SessionCommand>(COMMAND_QUEUE_LENGTH);
        let (event_tx, event_rx) = async_channel::bounded::<SessionEvent>(256);
        let (ssh_prompt_tx, ssh_prompts) = async_channel::bounded::<SessionHostKeyPrompt>(16);
        let (ssh_password_tx, ssh_password_prompts) =
            async_channel::bounded::<SessionPasswordPrompt>(16);

        // Build an initial snapshot synchronously on a temporary emulator or seed on worker start
        let initial_snapshot = {
            let mut seed = TerminalEmulator::new(size, scheme.clone(), 1_000)
                .context("initialize seed TerminalEmulator")?;
            seed.snapshot(true).context("initial terminal snapshot")?
        };
        let latest_frame = Arc::new(RwLock::new(initial_snapshot));
        // Build the live emulator here so the handle can share its `Term` before
        // the worker thread takes ownership of the emulator.
        let emulator = TerminalEmulator::new(size, scheme, max_scrollback)
            .context("initialize TerminalEmulator")?;
        let shared_term = emulator.term_handle();
        // A real connection is not online until the worker has opened it.
        let status = Arc::new(SessionStatus::new());
        let child_pid = Arc::new(AtomicU32::new(0));
        let input_budget = Arc::new(Mutex::new(InputBudget::default()));
        let input_error_pending = Arc::new(AtomicBool::new(false));
        let input_epoch = Arc::new(AtomicU64::new(0));
        let lifecycle = Arc::new(Mutex::new(None));
        let control_error_pending = Arc::new(AtomicBool::new(false));
        let worker_lifecycle = lifecycle.clone();
        let worker_control_error = control_error_pending.clone();
        let pending_search = Arc::new(Mutex::new(None));
        let worker_search = pending_search.clone();

        let agent_status = Arc::new(RwLock::new(None));
        let agent_viewed = Arc::new(AtomicBool::new(false));
        let agent_alert = Arc::new(AtomicU64::new(0));
        let worker_agent_alert = agent_alert.clone();
        let worker_agent_status = agent_status.clone();
        let worker_agent_viewed = agent_viewed.clone();
        let worker_epoch = input_epoch.clone();
        let worker_budget = input_budget.clone();
        let worker_input_error = input_error_pending.clone();
        let worker_frame = latest_frame.clone();
        let worker_status = status.clone();
        let worker_pid = child_pid.clone();
        let worker_profile = profile.clone();
        let mut initial_password = initial_password;
        let mut jump_passwords = jump_passwords;
        let thread_name = format!("metroterm-vt-{}", session_id);

        thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                let initial_password = initial_password.take();
                let jump_passwords = std::mem::take(&mut jump_passwords);
                // panic 隔离：worker 线程 panic 若不处理，会话会停在 Online 的僵尸态。
                // 捕获后把状态收敛为 Disconnected 并通知事件通道。
                let panic_status = worker_status.clone();
                let panic_events = event_tx.clone();
                let panic_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_session_worker(
                        worker_profile,
                        size,
                        emulator,
                        spawn_real_pty,
                        cmd_rx,
                        event_tx,
                        worker_frame,
                        worker_agent_status,
                        worker_agent_viewed,
                        worker_agent_alert,
                        worker_status,
                        worker_pid,
                        worker_budget,
                        worker_input_error,
                        worker_epoch,
                        worker_lifecycle,
                        worker_control_error,
                        worker_search,
                        ssh_prompt_tx,
                        ssh_password_tx,
                        initial_password,
                        jump_passwords,
                    );
                }));
                if panic_result.is_err() {
                    panic_status.set(SessionRuntimeState::Disconnected, &panic_events);
                }
            })
            .context("spawn alacritty_terminal session worker thread")?;

        Ok(Self {
            session_id,
            profile,
            cmd_tx,
            event_rx,
            ssh_prompts,
            ssh_password_prompts,
            latest_frame,
            agent_status,
            agent_viewed,
            agent_alert,
            status,
            #[cfg(any(target_os = "linux", test))]
            child_pid,
            input_budget,
            input_error_pending,
            input_epoch,
            lifecycle,
            control_error_pending,
            pending_search,
            shared_term,
        })
    }

    #[must_use]
    pub fn snapshot(&self) -> Arc<TerminalSnapshot> {
        self.latest_frame.read().clone()
    }

    /// Clone a handle to the live Alacritty `Term` shared with the session worker.
    ///
    /// The worker owns parsing and PTY I/O; readers may lock the handle briefly
    /// for rendering. Do not hold the lock across a render or block the worker.
    #[must_use]
    pub fn term_handle(&self) -> term_vt::SharedTerm {
        Arc::clone(&self.shared_term)
    }

    /// Only the detected agent metadata, never screen contents.
    #[must_use]
    pub fn agent_status(&self) -> Option<term_agent::AgentStatus> {
        if !self.is_alive()
            || self.input_epoch.load(Ordering::Acquire)
                != self.status.online_epoch.load(Ordering::Acquire)
        {
            return None;
        }
        *self.agent_status.read()
    }

    /// Whether this session is actively viewed by the user.
    pub fn set_agent_viewed(&self, viewed: bool) {
        self.agent_viewed.store(viewed, Ordering::Release);
    }

    /// Consume pending input-needed or prompted completion alerts for this connection generation.
    pub fn take_agent_alert(&self) -> bool {
        if !self.is_alive()
            || self.input_epoch.load(Ordering::Acquire)
                != self.status.online_epoch.load(Ordering::Acquire)
        {
            return false;
        }
        self.agent_alert.swap(0, Ordering::AcqRel) > 0
    }

    /// Compatibility alias for `take_agent_alert`; the pending event can also
    /// represent an agent waiting for input.
    pub fn take_agent_done(&self) -> bool {
        self.take_agent_alert()
    }

    /// Resolves the live working directory of the session (via `/proc/<pid>/cwd` on Linux,
    /// falling back to OSC 7 `cwd` reported by `alacritty_terminal`, then `profile.initial_cwd`).
    ///
    /// A remote path from OSC 7 is only validated as text: `is_dir()` would test the
    /// local filesystem and reject every directory on the other side of an SSH session.
    #[must_use]
    pub fn current_cwd(&self) -> Option<PathBuf> {
        let remote = self.profile.transport != TransportKind::Local;
        #[cfg(target_os = "linux")]
        {
            let pid = self.child_pid.load(Ordering::Relaxed);
            if pid > 0 {
                if let Ok(dir) = std::fs::read_link(format!("/proc/{pid}/cwd")) {
                    if dir.is_dir() {
                        return Some(dir);
                    }
                }
            }
        }
        if let Some(osc_cwd) = self.snapshot().cwd.as_deref() {
            if let Some(candidate) = resolve_reported_cwd(osc_cwd, remote) {
                return Some(candidate);
            }
        }
        self.profile.initial_cwd.clone()
    }

    /// (major, minor) device of the local PTY's controlling terminal, observed through the shell
    /// child process on Linux. Remote/serial/preview sessions and other platforms return None.
    /// This lets the desktop MCP bind a caller's controlling terminal to exactly one local
    /// session; it is an observation, never an authorization capability by itself.
    #[must_use]
    pub fn local_tty_device(&self) -> Option<(u64, u64)> {
        #[cfg(target_os = "linux")]
        {
            let pid = self.child_pid.load(Ordering::Relaxed);
            if pid > 0 {
                if let Ok(text) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                    if let Some(index) = text.rfind(')') {
                        let rest = &text[index + 1..];
                        if let Some(tty_nr) = rest
                            .split_whitespace()
                            .nth(4)
                            .and_then(|field| field.parse::<u64>().ok())
                        {
                            return Some((
                                (tty_nr >> 8) & 0xfff,
                                (tty_nr & 0xff) | ((tty_nr >> 12) & 0xfff00),
                            ));
                        }
                    }
                }
            }
        }
        None
    }

    /// Session events for a **single consumer**.
    ///
    /// `async_channel` load-balances: cloning this `Receiver` splits the stream
    /// rather than broadcasting, so each event reaches exactly one clone. Drive
    /// the stream from one pump and fan out downstream instead of cloning it.
    #[must_use]
    pub fn events(&self) -> &Receiver<SessionEvent> {
        &self.event_rx
    }

    /// Poll connection-bound host-key questions.
    pub fn ssh_host_key_prompts(&self) -> &Receiver<SessionHostKeyPrompt> {
        &self.ssh_prompts
    }

    pub fn ssh_prompt_is_current(&self, prompt: &SessionHostKeyPrompt) -> bool {
        !prompt.answer.is_closed()
            && Arc::ptr_eq(&self.input_epoch, &prompt.owner)
            && self.input_epoch.load(Ordering::Acquire) == prompt.epoch
    }

    /// Serialize approval with disconnect/reconnect/shutdown requests so a stale
    /// question can never approve a later connection generation.
    pub fn answer_ssh_prompt(&self, prompt: SessionHostKeyPrompt, approved: bool) -> bool {
        let _lifecycle = self.lifecycle.lock();
        if !self.ssh_prompt_is_current(&prompt) {
            return false;
        }
        let decision = if approved {
            HostKeyDecision::AcceptAndSave
        } else {
            HostKeyDecision::Reject
        };
        prompt.answer.try_send(decision).is_ok()
    }

    /// Trust this host key for the current connection only. The key is not
    /// written to `known_hosts`, so the next connection asks again.
    pub fn answer_ssh_prompt_once(&self, prompt: SessionHostKeyPrompt) -> bool {
        let _lifecycle = self.lifecycle.lock();
        if !self.ssh_prompt_is_current(&prompt) {
            return false;
        }
        prompt.answer.try_send(HostKeyDecision::AcceptOnce).is_ok()
    }

    pub fn ssh_password_prompts(&self) -> &Receiver<SessionPasswordPrompt> {
        &self.ssh_password_prompts
    }

    pub fn ssh_password_prompt_is_current(&self, prompt: &SessionPasswordPrompt) -> bool {
        !prompt.answer.is_closed()
            && Arc::ptr_eq(&self.input_epoch, &prompt.owner)
            && self.input_epoch.load(Ordering::Acquire) == prompt.epoch
    }

    /// `None` cancels by dropping the response channel. Secrets are never stored
    /// in the profile; stale replies are dropped and zeroized.
    pub fn answer_ssh_password(
        &self,
        prompt: SessionPasswordPrompt,
        secret: Option<zeroize::Zeroizing<String>>,
    ) -> bool {
        let _lifecycle = self.lifecycle.lock();
        if !self.ssh_password_prompt_is_current(&prompt) {
            return false;
        }
        match secret {
            Some(secret) if secret.len() <= 4096 => prompt
                .answer
                .try_send(SessionPasswordAnswer::Secret {
                    value: secret,
                    remember: false,
                })
                .is_ok(),
            _ => false,
        }
    }

    pub fn answer_ssh_password_and_remember(
        &self,
        prompt: SessionPasswordPrompt,
        secret: zeroize::Zeroizing<String>,
    ) -> bool {
        let _lifecycle = self.lifecycle.lock();
        self.ssh_password_prompt_is_current(&prompt)
            && matches!(prompt.kind, SessionAuthPromptKind::Password)
            && secret.len() <= 4096
            && prompt
                .answer
                .try_send(SessionPasswordAnswer::Secret {
                    value: secret,
                    remember: true,
                })
                .is_ok()
    }
    pub fn use_stored_ssh_password(&self, prompt: SessionPasswordPrompt) -> bool {
        let _lifecycle = self.lifecycle.lock();
        self.ssh_password_prompt_is_current(&prompt)
            && matches!(prompt.kind, SessionAuthPromptKind::Password)
            && prompt
                .answer
                .try_send(SessionPasswordAnswer::UseStored)
                .is_ok()
    }
    pub fn forget_stored_ssh_password(&self, prompt: SessionPasswordPrompt) -> bool {
        let _lifecycle = self.lifecycle.lock();
        self.ssh_password_prompt_is_current(&prompt)
            && matches!(prompt.kind, SessionAuthPromptKind::Password)
            && prompt
                .answer
                .try_send(SessionPasswordAnswer::ForgetStored)
                .is_ok()
    }

    /// Select keyboard-interactive only from the initial password-method prompt.
    pub fn choose_ssh_keyboard_interactive(&self, prompt: SessionPasswordPrompt) -> bool {
        let _lifecycle = self.lifecycle.lock();
        self.ssh_password_prompt_is_current(&prompt)
            && matches!(prompt.kind, SessionAuthPromptKind::Password)
            && prompt
                .answer
                .try_send(SessionPasswordAnswer::KeyboardInteractive)
                .is_ok()
    }

    /// Switch an in-progress private-key prompt back to password authentication.
    /// The worker asks for the method again instead of failing the connection.
    pub fn use_ssh_password(&self, prompt: SessionPasswordPrompt) -> bool {
        let _lifecycle = self.lifecycle.lock();
        self.ssh_password_prompt_is_current(&prompt)
            && prompt.accepts_password_switch()
            && prompt
                .answer
                .try_send(SessionPasswordAnswer::UsePassword)
                .is_ok()
    }

    /// Select private-key authentication without saving the key path or passphrase.
    pub fn choose_ssh_private_key(&self, prompt: SessionPasswordPrompt) -> bool {
        let _lifecycle = self.lifecycle.lock();
        self.ssh_password_prompt_is_current(&prompt)
            && matches!(prompt.kind, SessionAuthPromptKind::Password)
            && prompt
                .answer
                .try_send(SessionPasswordAnswer::PrivateKey)
                .is_ok()
    }

    #[must_use]
    pub fn is_alive(&self) -> bool {
        matches!(
            self.runtime_state(),
            SessionRuntimeState::Online | SessionRuntimeState::ReadClosed
        )
    }

    /// Capture a currently online generation for delayed input.
    #[must_use]
    pub fn input_lease(&self) -> Option<SessionInputLease> {
        let lease = SessionInputLease {
            session: self.clone(),
            epoch: self.input_epoch.load(Ordering::Acquire),
        };
        lease.is_current().then_some(lease)
    }

    /// Borrow the authenticated SSH connection for a separate SFTP or direct
    /// TCP consumer. Retain the lease for the lifetime of its channels; close
    /// those channels and release it when `is_current` becomes false.
    #[must_use]
    pub fn shared_ssh(&self) -> Option<SharedSshLease> {
        if !self.is_alive() || self.profile.transport != TransportKind::Ssh {
            return None;
        }
        let trust = dirs::home_dir()?.join(".metroterm").join("ssh");
        let key = ssh_pool::PoolKey::new(&self.profile, &trust);
        ssh_pool::for_owner(&key, &self.input_epoch)
    }

    /// Current state, independent of delivery of the bounded event stream.
    #[must_use]
    pub fn runtime_state(&self) -> SessionRuntimeState {
        self.status.get()
    }

    pub(crate) fn send_input(&self, cmd: SessionCommand) -> bool {
        let bytes = cmd.input_bytes().expect("input command");
        if !self.input_budget.lock().reserve(bytes) {
            self.input_error_pending.store(true, Ordering::Release);
            return false;
        }
        if let Err(err) = self.cmd_tx.try_send(cmd) {
            self.input_budget.lock().release(bytes);
            if matches!(err, async_channel::TrySendError::Full(_)) {
                self.input_error_pending.store(true, Ordering::Release);
            }
            return false;
        }
        true
    }

    pub(crate) fn send_control(&self, cmd: SessionCommand) {
        if matches!(
            self.cmd_tx.try_send(cmd),
            Err(async_channel::TrySendError::Full(_))
        ) {
            self.control_error_pending.store(true, Ordering::Release);
        }
    }

    pub fn send_raw(&self, bytes: impl Into<Vec<u8>>) {
        self.send_input(SessionCommand::WriteRaw(
            self.input_epoch.load(Ordering::Acquire),
            bytes.into(),
        ));
    }
    pub fn send_key(&self, key: VtKeyInput) {
        self.send_input(SessionCommand::Key(
            self.input_epoch.load(Ordering::Acquire),
            key,
        ));
    }
    pub fn send_mouse(&self, mouse: VtMouseInput) {
        self.send_input(SessionCommand::Mouse(
            self.input_epoch.load(Ordering::Acquire),
            mouse,
        ));
    }
    pub fn send_focus(&self, focused: bool) {
        self.send_input(SessionCommand::Focus(
            self.input_epoch.load(Ordering::Acquire),
            focused,
        ));
    }
    pub fn send_paste(&self, text: impl Into<String>) {
        self.send_input(SessionCommand::Paste(
            self.input_epoch.load(Ordering::Acquire),
            text.into(),
        ));
    }

    pub fn resize(&self, size: TerminalGridSize) {
        self.send_control(SessionCommand::Resize(size));
    }

    pub fn scroll(&self, cmd: ScrollCommand) {
        self.send_control(SessionCommand::Scroll(cmd));
    }

    pub fn apply_scheme(&self, scheme: TerminalScheme) {
        self.send_control(SessionCommand::ApplyScheme(scheme));
    }

    pub fn clear_scrollback(&self) {
        self.send_control(SessionCommand::ClearScrollback);
    }

    /// Search requests are processed on the VT owner thread, not the UI thread.
    pub fn set_search(&self, query: String) {
        if query.len() <= 1024 {
            // Coalesce edits and preserve the latest request even if the command queue is full.
            *self.pending_search.lock() = Some(query);
        }
    }

    pub fn navigate_search(&self, older: bool) {
        self.send_control(SessionCommand::NavigateSearch { older });
    }

    /// Capture retained text and its matching viewport in one worker-thread operation.
    pub fn capture_all_selection(
        &self,
    ) -> Receiver<std::result::Result<(Arc<TerminalSnapshot>, String), String>> {
        let (reply, rx) = async_channel::bounded(1);
        if let Err(error) = self
            .cmd_tx
            .try_send(SessionCommand::CaptureAllSelection { reply })
        {
            let (cmd, message) = match error {
                async_channel::TrySendError::Full(cmd) => (cmd, "Session command queue is full"),
                async_channel::TrySendError::Closed(cmd) => (cmd, "Session is closed"),
            };
            if let SessionCommand::CaptureAllSelection { reply } = cmd {
                let _ = reply.try_send(Err(message.to_owned()));
            }
        }
        rx
    }

    /// Capture a logical line only if the originally clicked viewport row is still current.
    pub fn capture_logical_line(
        &self,
        expected: Arc<TerminalSnapshot>,
        row: u16,
    ) -> Receiver<std::result::Result<String, String>> {
        let (reply, rx) = async_channel::bounded(1);
        if let Err(error) = self.cmd_tx.try_send(SessionCommand::CaptureLogicalLine {
            expected,
            row,
            reply,
        }) {
            let (cmd, message) = match error {
                async_channel::TrySendError::Full(cmd) => (cmd, "Session command queue is full"),
                async_channel::TrySendError::Closed(cmd) => (cmd, "Session is closed"),
            };
            if let SessionCommand::CaptureLogicalLine { reply, .. } = cmd {
                let _ = reply.try_send(Err(message.to_owned()));
            }
        }
        rx
    }

    /// Queue a consistent capture on the emulator thread without blocking the UI.
    pub fn export_retained_text(&self) -> Receiver<std::result::Result<String, String>> {
        self.export_retained(false)
    }

    /// Queue a bounded normal-buffer VT-style capture, excluding alternate-screen contents.
    pub fn export_retained_ansi(&self) -> Receiver<std::result::Result<String, String>> {
        self.export_retained(true)
    }

    pub(crate) fn export_retained(
        &self,
        ansi: bool,
    ) -> Receiver<std::result::Result<String, String>> {
        let (tx, rx) = async_channel::bounded(1);
        if let Err(error) = self
            .cmd_tx
            .try_send(SessionCommand::ExportRetained { ansi, reply: tx })
        {
            let (cmd, reason) = match error {
                async_channel::TrySendError::Full(cmd) => (cmd, "Session command queue is full"),
                async_channel::TrySendError::Closed(cmd) => (cmd, "Session is closed"),
            };
            if let SessionCommand::ExportRetained { reply, .. } = cmd {
                let _ = reply.try_send(Err(reason.to_owned()));
            }
        }
        rx
    }

    pub(crate) fn request_lifecycle(&self, action: LifecycleAction) {
        let mut pending = self.lifecycle.lock();
        if matches!(*pending, Some(SessionCommand::Shutdown)) {
            return;
        }
        let epoch = self
            .input_epoch
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        *pending = Some(match action {
            LifecycleAction::Disconnect => SessionCommand::Disconnect(epoch),
            LifecycleAction::Reconnect => SessionCommand::Reconnect(epoch),
            LifecycleAction::Shutdown => SessionCommand::Shutdown,
        });
    }

    pub fn disconnect(&self) {
        self.request_lifecycle(LifecycleAction::Disconnect);
    }
    pub fn reconnect(&self) {
        self.request_lifecycle(LifecycleAction::Reconnect);
    }
    pub fn shutdown(&self) {
        self.request_lifecycle(LifecycleAction::Shutdown);
    }
}

/// Decide whether a directory reported by the shell (OSC 7) is usable.
///
/// A remote path belongs to the remote host, so it is validated as text only;
/// `is_dir()` would test the local filesystem and reject every remote directory.
pub(crate) fn resolve_reported_cwd(reported: &str, remote: bool) -> Option<PathBuf> {
    let stripped = reported
        .strip_prefix("file://localhost")
        .or_else(|| reported.strip_prefix("file://"))
        .unwrap_or(reported);
    if stripped.is_empty() || stripped.chars().any(char::is_control) {
        return None;
    }
    let candidate = PathBuf::from(stripped);
    if remote || candidate.is_dir() {
        Some(candidate)
    } else {
        None
    }
}

pub(crate) enum LifecycleAction {
    Disconnect,
    Reconnect,
    Shutdown,
}

pub(crate) enum WorkerByteEvent {
    PtyOutput(u64, Vec<u8>),
    PtyEof(u64, Option<u32>),
    PtyError(u64, String),
    TcpConnected(u64),
    TcpReadClosed(u64),
    TcpError(u64, String),
    SshConnected(u64),
    SshError(u64, String),
    SshNotice(u64, &'static str),
    SshEof(u64),
}

pub(crate) fn sanitized_error_text(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(256).collect()
}

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// Readers can outlive their PTY. Accept data and EOF only from the current
// generation so a delayed old reader cannot modify the new session.
pub(crate) fn current_byte_event(
    event: WorkerByteEvent,
    generation: u64,
) -> Option<WorkerByteEvent> {
    match &event {
        WorkerByteEvent::PtyOutput(id, _)
        | WorkerByteEvent::PtyEof(id, _)
        | WorkerByteEvent::PtyError(id, _)
        | WorkerByteEvent::TcpConnected(id)
        | WorkerByteEvent::TcpReadClosed(id)
        | WorkerByteEvent::TcpError(id, _)
        | WorkerByteEvent::SshConnected(id)
        | WorkerByteEvent::SshError(id, _)
        | WorkerByteEvent::SshNotice(id, _)
        | WorkerByteEvent::SshEof(id)
            if *id == generation =>
        {
            Some(event)
        }
        _ => None,
    }
}
