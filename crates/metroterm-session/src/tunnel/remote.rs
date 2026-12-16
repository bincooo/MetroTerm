//! SSH remote forwards are registered per connection before requesting the server.
//! Unsolicited or no-longer-owned channels are rejected by the SSH handler.
use super::{Counters, MAX_CLIENTS, SETUP_TIMEOUT, TunnelHandle, spawn_tunnel};
use crate::SharedSshLease;
use parking_lot::Mutex;
use russh::{Channel, client};
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::{net::TcpStream, sync::watch, task::JoinSet};

type ForwardChannel = Channel<client::Msg>;
struct Route {
    token: u64,
    enabled: bool,
    sender: async_channel::Sender<ForwardChannel>,
}
#[derive(Default)]
pub(crate) struct Registry {
    routes: Mutex<HashMap<u16, Route>>,
    poisoned: Mutex<HashSet<u16>>,
    next: std::sync::atomic::AtomicU64,
}
impl Registry {
    fn reserve(
        self: &Arc<Self>,
        port: u16,
    ) -> anyhow::Result<(Registration, async_channel::Receiver<ForwardChannel>)> {
        let poisoned = self.poisoned.lock();
        if poisoned.contains(&port) {
            anyhow::bail!(
                "Remote forwarding cleanup was not confirmed; reconnect before using this port"
            );
        }
        let mut routes = self.routes.lock();
        if routes.contains_key(&port) {
            anyhow::bail!("Remote forwarding port already in use by this SSH connection");
        }
        let (sender, receiver) = async_channel::bounded(MAX_CLIENTS);
        let token = self.next.fetch_add(1, Ordering::Relaxed);
        routes.insert(
            port,
            Route {
                token,
                enabled: false,
                sender,
            },
        );
        Ok((
            Registration {
                registry: self.clone(),
                port,
                token,
            },
            receiver,
        ))
    }
    fn poison(&self, port: u16) {
        self.poisoned.lock().insert(port);
    }
    pub(crate) fn deliver(&self, address: &str, port: u32, channel: ForwardChannel) -> bool {
        // We request exactly IPv4 loopback, and never dispatch an unrelated channel.
        if address != "127.0.0.1" || port > u16::MAX as u32 {
            return false;
        }
        let routes = self.routes.lock();
        routes
            .get(&(port as u16))
            .is_some_and(|route| route.enabled && route.sender.try_send(channel).is_ok())
    }
}
struct Registration {
    registry: Arc<Registry>,
    port: u16,
    token: u64,
}
impl Registration {
    fn enable(&self) {
        if let Some(route) = self.registry.routes.lock().get_mut(&self.port) {
            if route.token == self.token {
                route.enabled = true;
            }
        }
    }
    fn disable(&self) {
        if let Some(route) = self.registry.routes.lock().get_mut(&self.port) {
            if route.token == self.token {
                route.enabled = false;
            }
        }
    }
}
impl Drop for Registration {
    fn drop(&mut self) {
        let mut routes = self.registry.routes.lock();
        if routes
            .get(&self.port)
            .is_some_and(|route| route.token == self.token)
        {
            routes.remove(&self.port);
        }
    }
}

/// Requests an IPv4-loopback remote listener. Server-side policy may override
/// the bind. The local target can be any numeric address or hostname selected
/// by the user. Stopping is best-effort until the server confirms cancellation.
#[must_use]
pub fn start_remote(lease: SharedSshLease, remote_port: u16, target: SocketAddr) -> TunnelHandle {
    start_remote_to(lease, remote_port, target.ip().to_string(), target.port())
}
/// As [`start_remote`], with a target name resolved on this computer.
#[must_use]
pub fn start_remote_to(
    lease: SharedSshLease,
    remote_port: u16,
    host: String,
    target_port: u16,
) -> TunnelHandle {
    spawn_tunnel(
        move |stop_rx, counters, ready_tx| {
            run(
                lease,
                remote_port,
                (host, target_port),
                stop_rx,
                counters,
                ready_tx,
            )
        },
        |error| format!("{error:#}"),
    )
}
async fn run(
    lease: SharedSshLease,
    port: u16,
    target: (String, u16),
    mut stop: watch::Receiver<bool>,
    stats: Arc<Counters>,
    ready: async_channel::Sender<Result<SocketAddr, String>>,
) -> anyhow::Result<()> {
    if port == 0
        || target.1 == 0
        || target.0.is_empty()
        || target.0.len() > 255
        || target
            .0
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        anyhow::bail!("Remote port and a valid destination host and port are required");
    }
    if !lease.is_current() || *stop.borrow() {
        anyhow::bail!("SSH lease is no longer current");
    }
    let (registration, incoming) = lease.remote_registry().reserve(port)?;
    let requested = tokio::time::timeout(SETUP_TIMEOUT, lease.request_remote_forward(port)).await;
    let failure = match requested {
        Ok(Ok(())) => None,
        Ok(Err(error)) => {
            if matches!(
                error.downcast_ref::<russh::Error>(),
                Some(russh::Error::RequestDenied)
            ) {
                return Err(error);
            }
            Some(format!("Remote forward request failed: {error:#}"))
        }
        Err(_) => Some("Remote forward request timed out".to_owned()),
    };
    if let Some(reason) = failure {
        let cancelled =
            tokio::time::timeout(Duration::from_secs(5), lease.cancel_remote_forward(port)).await;
        if !matches!(cancelled, Ok(Ok(()))) {
            registration.registry.poison(port);
        }
        anyhow::bail!(
            "{reason}; cancellation result: {cancelled:?}; listener may remain until SSH disconnects"
        );
    }
    let mut clients = JoinSet::new();
    let result = if *stop.borrow() || !lease.is_current() {
        Err(anyhow::anyhow!("Tunnel stopped before startup"))
    } else {
        registration.enable();
        if ready
            .try_send(Ok(SocketAddr::from(([127, 0, 0, 1], port))))
            .is_err()
        {
            registration.disable();
        }
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        loop {
            if ready.is_closed() || *stop.borrow() {
                break Ok(());
            }
            tokio::select! {
                _ = stop.changed() => if *stop.borrow() { break Ok(()); },
                _ = tick.tick() => if !lease.is_current() { break Err(anyhow::anyhow!("SSH session changed or disconnected")); },
                Some(_) = clients.join_next(), if !clients.is_empty() => {},
                channel = incoming.recv() => {
                    let Ok(channel) = channel else { break Err(anyhow::anyhow!("Remote forwarding registry closed")); };
                    if clients.len() >= MAX_CLIENTS { stats.failure("Too many concurrent connections"); drop(channel); continue; }
                    stats.accepted.fetch_add(1, Ordering::Relaxed);
                    let stats = stats.clone();
                    let target = target.clone();
                    clients.spawn(async move {
                        let _active = stats.activate();
                        let result = async {
                            let local = tokio::time::timeout(SETUP_TIMEOUT, TcpStream::connect((target.0.as_str(), target.1))).await??;
                            let mut local = super::meter::Metered { inner: local, read: &stats.received, written: &stats.sent };
                            let mut remote = channel.into_stream();
                            tokio::io::copy_bidirectional(&mut remote, &mut local).await?;
                            Ok::<(), anyhow::Error>(())
                        }.await;
                        if let Err(error) = result { stats.failure(error); }
                    });
                }
            }
        }
    };
    registration.disable();
    clients.abort_all();
    while clients.join_next().await.is_some() {}
    let cancelled =
        tokio::time::timeout(Duration::from_secs(5), lease.cancel_remote_forward(port)).await;
    match cancelled {
        Ok(Ok(())) => result,
        other => {
            registration.registry.poison(port);
            anyhow::bail!(
                "Remote forward cleanup failed ({other:?}); listener may remain until SSH disconnects; prior result: {result:?}"
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_cleanup_prevents_port_reuse_on_same_connection() {
        let registry = Arc::new(Registry::default());
        let (registration, _receiver) = registry.reserve(1234).unwrap();
        assert!(registry.reserve(1234).is_err());
        registry.poison(1234);
        drop(registration);
        assert!(registry.reserve(1234).is_err());
        assert!(registry.reserve(1235).is_ok());
        assert!(Arc::new(Registry::default()).reserve(1234).is_ok());
    }
}
