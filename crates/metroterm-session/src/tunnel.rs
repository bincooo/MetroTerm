//! Bounded SSH local and dynamic forwarding bound to loopback only.
//!
//! These primitives are not yet connected to the desktop UI. Dropping or stopping
//! a handle cancels its listener and active connections; the lease must stay current.
mod meter;
pub(crate) mod remote;
mod socks;
use crate::SharedSshLease;
pub use remote::{start_remote, start_remote_to};
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::watch,
    task::JoinSet,
};

const MAX_CLIENTS: usize = 64;
const SETUP_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug)]
pub enum LocalKind {
    Fixed {
        host: String,
        port: u16,
    },
    /// SOCKS4, SOCKS4a and SOCKS5 CONNECT, without authentication.
    Dynamic,
}
#[derive(Default)]
struct Counters {
    accepted: AtomicU64,
    active: AtomicU64,
    last_error: parking_lot::Mutex<Option<String>>,
    sent: AtomicU64,
    received: AtomicU64,
    failed: AtomicU64,
}
impl Counters {
    fn failure(&self, error: impl std::fmt::Display) {
        self.failed.fetch_add(1, Ordering::Relaxed);
        *self.last_error.lock() = Some(
            error.to_string().chars().map(|c| {
                if c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') { '�' } else { c }
            }).take(512).collect(),
        );
    }
    fn activate(&self) -> Active<'_> {
        self.active.fetch_add(1, Ordering::Relaxed);
        Active(&self.active)
    }
}
struct Active<'a>(&'a AtomicU64);
impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}
/// Counters are best-effort socket I/O, not proof of delivery to the peer.
/// Sent is listener-to-target; received is target-to-listener. SOCKS setup is excluded.
#[derive(Clone, Copy, Debug)]
pub struct TunnelStats {
    pub accepted: u64,
    pub active: u64,
    pub sent: u64,
    pub received: u64,
    pub failed: u64,
}
/// `ready` reports the actual bound address, and `finished` reports the listener's final status.
pub struct TunnelHandle {
    pub ready: async_channel::Receiver<Result<SocketAddr, String>>,
    pub finished: async_channel::Receiver<Result<(), String>>,
    stop: watch::Sender<bool>,
    counters: Arc<Counters>,
}
impl TunnelHandle {
    pub fn stop(&self) {
        let _ = self.stop.send(true);
    }
    /// Last failed connection, if any; may include server-provided error text.
    #[must_use]
    pub fn last_error(&self) -> Option<String> {
        self.counters.last_error.lock().clone()
    }
    #[must_use]
    pub fn stats(&self) -> TunnelStats {
        TunnelStats {
            accepted: self.counters.accepted.load(Ordering::Relaxed),
            active: self.counters.active.load(Ordering::Relaxed),
            sent: self.counters.sent.load(Ordering::Relaxed),
            received: self.counters.received.load(Ordering::Relaxed),
            failed: self.counters.failed.load(Ordering::Relaxed),
        }
    }
}
impl Drop for TunnelHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts a listener on a numeric loopback address only, with at most 64 clients.
/// Port zero chooses an ephemeral port. No user data is sent before SSH accepts
/// a direct-tcpip channel. Byte counters track local socket I/O in real time.
#[must_use]
pub fn start_local(lease: SharedSshLease, bind: SocketAddr, kind: LocalKind) -> TunnelHandle {
    spawn_tunnel(
        move |stop_rx, counters, ready_tx| run(lease, bind, kind, stop_rx, counters, ready_tx),
        |error| error.to_string(),
    )
}

/// Create the shared channels and runtime task for a tunnel handle. `run` receives
/// the stop signal, counters and the ready channel used to report the bound address.
fn spawn_tunnel<F, Fut>(run: F, format_error: fn(&anyhow::Error) -> String) -> TunnelHandle
where
    F: FnOnce(
            watch::Receiver<bool>,
            Arc<Counters>,
            async_channel::Sender<Result<SocketAddr, String>>,
        ) -> Fut
        + Send
        + 'static,
    Fut: std::future::Future<Output = anyhow::Result<()>> + Send + 'static,
{
    let (ready_tx, ready) = async_channel::bounded(1);
    let (done_tx, finished) = async_channel::bounded(1);
    let (stop, stop_rx) = watch::channel(false);
    let counters = Arc::new(Counters::default());
    let handle = TunnelHandle {
        ready,
        finished,
        stop,
        counters: counters.clone(),
    };
    let runtime = match crate::ssh_pool::runtime() {
        Ok(r) => r,
        Err(e) => {
            let _ = ready_tx.try_send(Err(e.to_string()));
            let _ = done_tx.try_send(Err(e.to_string()));
            return handle;
        }
    };
    runtime.spawn(async move {
        let result = run(stop_rx, counters, ready_tx.clone())
            .await
            .map_err(|error| format_error(&error));
        if let Err(e) = &result {
            let _ = ready_tx.try_send(Err(e.clone()));
        }
        let _ = done_tx.send(result).await;
    });
    handle
}

async fn run(
    lease: SharedSshLease,
    bind: SocketAddr,
    kind: LocalKind,
    mut stop: watch::Receiver<bool>,
    stats: Arc<Counters>,
    ready: async_channel::Sender<Result<SocketAddr, String>>,
) -> anyhow::Result<()> {
    if !bind.ip().is_loopback() {
        anyhow::bail!("Forward listener must bind a loopback address");
    }
    if let LocalKind::Fixed { host, port } = &kind {
        if host.is_empty() || host.len() > 255 || host.chars().any(char::is_control) || *port == 0 {
            anyhow::bail!("Invalid forwarding destination");
        }
    }
    if !lease.is_current() {
        anyhow::bail!("SSH lease is no longer current");
    }
    let listener = TcpListener::bind(bind).await?;
    if *stop.borrow() || !lease.is_current() {
        anyhow::bail!("Tunnel stopped before startup");
    }
    ready.send(Ok(listener.local_addr()?)).await?;
    let mut clients = JoinSet::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    loop {
        tokio::select! {
            _ = stop.changed() => if *stop.borrow() { break; },
            _ = tick.tick() => if !lease.is_current() { anyhow::bail!("SSH session changed or disconnected"); },
            Some(_) = clients.join_next(), if !clients.is_empty() => {},
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                if clients.len() >= MAX_CLIENTS { stats.failure("Too many concurrent connections"); continue; }
                stats.accepted.fetch_add(1, Ordering::Relaxed);
                let lease = lease.clone(); let kind = kind.clone(); let stats = stats.clone();
                clients.spawn(async move {
                    let _active = stats.activate();
                    if let Err(error) = serve(stream, lease, kind, &stats).await { stats.failure(error); }
                });
            }
        }
    }
    clients.abort_all();
    while clients.join_next().await.is_some() {}
    Ok(())
}
async fn serve(
    mut stream: TcpStream,
    lease: SharedSshLease,
    kind: LocalKind,
    stats: &Counters,
) -> anyhow::Result<()> {
    let (host, port, request) = match kind {
        LocalKind::Fixed { host, port } => (host, port, None),
        LocalKind::Dynamic => {
            let request =
                tokio::time::timeout(SETUP_TIMEOUT, socks::negotiate(&mut stream)).await??;
            (request.host.clone(), request.port, Some(request))
        }
    };
    let opened = tokio::time::timeout(SETUP_TIMEOUT, lease.open_direct_tcpip(&host, port)).await;
    let channel = match opened {
        Ok(Ok(channel)) => channel,
        error => {
            if let Some(request) = request {
                let _ = request.reply(&mut stream, false).await;
            }
            anyhow::bail!("SSH direct forwarding failed: {error:?}");
        }
    };
    if let Some(request) = request {
        request.reply(&mut stream, true).await?;
    }
    let mut channel = channel.into_stream();
    let mut stream = meter::Metered {
        inner: stream,
        read: &stats.sent,
        written: &stats.received,
    };
    tokio::io::copy_bidirectional(&mut stream, &mut channel).await?;
    Ok(())
}

#[cfg(test)]
mod error_tests {
    use super::*;

    #[test]
    fn failed_connection_error_is_bounded_and_strips_control_characters() {
        let counters = Counters::default();
        counters.failure(format!("bad\x1b\n\u{202e}{}", "x".repeat(600)));
        let message = counters.last_error.lock().clone().unwrap();
        assert_eq!(message.chars().count(), 512);
        assert!(message.starts_with("bad���"));
        assert!(!message.chars().any(char::is_control));
        assert_eq!(counters.failed.load(Ordering::Relaxed), 1);
    }
}
