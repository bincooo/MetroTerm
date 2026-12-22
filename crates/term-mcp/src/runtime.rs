//! Explicit, owned desktop server lifecycle for applications without a Tokio runtime.
//! This does not start itself, persist credentials, or integrate with the desktop UI.
use crate::{McpConfig, bridge::UiBridge, transport::McpServer};
use std::{sync::mpsc, thread, time::Duration};
use tokio::sync::oneshot;

const START_TIMEOUT: Duration = Duration::from_secs(5);

/// Owns the listener thread. Start and shutdown may block and belong on a background thread.
/// Dropping the owner also stops it; the owner must live no longer than the desktop bridge.
pub struct McpRuntime {
    stop: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl McpRuntime {
    /// Explicitly starts the desktop service and waits for actual bind success. Never starts on
    /// invalid settings, a port conflict or a missing bridge. Startup timeout fails closed.
    /// Write tools exist only when the user explicitly enabled writes; they still require
    /// per-action approval in the UI and cannot execute without it.
    pub fn start(config: McpConfig, bridge: UiBridge) -> Result<Self, String> {
        config.validate().map_err(str::to_owned)?;
        if !config.enabled {
            return Err("MCP is disabled".into());
        }
        if !bridge.is_available() {
            return Err("desktop bridge unavailable".into());
        }
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (stop_tx, stop_rx) = oneshot::channel();
        let thread = thread::Builder::new()
            .name("metroterm-mcp".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = ready_tx.send(Err(error.to_string()));
                        return;
                    }
                };
                runtime.block_on(async move {
                    let bridge_liveness = bridge.clone();
                    match McpServer::start_with_bridge(config, bridge).await {
                        Ok(mut server) => {
                            if !bridge_liveness.is_available() {
                                let _ = ready_tx.send(Err("desktop bridge unavailable".into()));
                            } else if ready_tx.send(Ok(())).is_ok() {
                                tokio::select! {
                                    _ = stop_rx => {},
                                    () = bridge_liveness.closed() => {},
                                    () = server.terminated() => {},
                                }
                            }
                            server.shutdown();
                        }
                        Err(error) => {
                            let _ = ready_tx.send(Err(error));
                        }
                    }
                });
            })
            .map_err(|error| error.to_string())?;
        match ready_rx.recv_timeout(START_TIMEOUT) {
            Ok(Ok(())) => Ok(Self {
                stop: Some(stop_tx),
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                // The worker owns the receiver; cancellation before or after bind closes it.
                let _ = stop_tx.send(());
                // Do not wait on a potentially stalled startup. The detached worker cannot
                // remain serving: it observes the dropped readiness receiver or stop signal.
                drop(thread);
                Err("MCP startup timed out or worker exited".into())
            }
        }
    }

    /// A momentary liveness observation; it does not prove a request will succeed.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
    }

    /// Stops accepting work, terminates in-flight requests and waits for the runtime thread.
    /// May block: invoke outside the GPUI thread.
    pub fn shutdown(&mut self) -> Result<(), &'static str> {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            thread.join().map_err(|_| "MCP worker panicked")?;
        }
        Ok(())
    }
}

impl Drop for McpRuntime {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    const TOKEN: &str = "abcdefghijklmnopqrstuvwxyzABCDEF";
    fn config() -> McpConfig {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        McpConfig {
            enabled: true,
            port,
            token: TOKEN.into(),
            allow_write: false,
        }
    }
    fn ping(config: &McpConfig) -> String {
        let mut conn = std::net::TcpStream::connect(config.bind_address()).unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        write!(conn, "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", config.port, body.len()).unwrap();
        let mut result = String::new();
        conn.read_to_string(&mut result).unwrap();
        result
    }
    #[test]
    fn starts_stops_and_restarts_without_leaking_listener() {
        let config = config();
        let (bridge, _receiver) = UiBridge::new();
        let mut runtime = McpRuntime::start(config.clone(), bridge.clone()).unwrap();
        assert!(ping(&config).contains("200 OK"));
        runtime.shutdown().unwrap();
        assert!(std::net::TcpStream::connect(config.bind_address()).is_err());
        let second = McpRuntime::start(config.clone(), bridge).unwrap();
        assert!(ping(&config).contains("200 OK"));
        drop(second);
        assert!(std::net::TcpStream::connect(config.bind_address()).is_err());
    }
    #[test]
    fn dropped_desktop_receiver_stops_listener_automatically() {
        let config = config();
        let (bridge, receiver) = UiBridge::new();
        let mut runtime = McpRuntime::start(config.clone(), bridge).unwrap();
        assert!(ping(&config).contains("200 OK"));
        drop(receiver);
        let start = std::time::Instant::now();
        while !runtime.thread.as_ref().unwrap().is_finished() {
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "runtime outlived desktop bridge"
            );
            std::thread::yield_now();
        }
        runtime.shutdown().unwrap();
        assert!(std::net::TcpStream::connect(config.bind_address()).is_err());
    }
    #[test]
    fn shutdown_cancels_inflight_desktop_read() {
        let config = config();
        let (bridge, mut receiver) = UiBridge::new();
        let mut runtime = McpRuntime::start(config.clone(), bridge).unwrap();
        let addr = config.bind_address();
        let request = std::thread::spawn(move || {
            let mut conn = std::net::TcpStream::connect(addr).unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_terminals","arguments":{}}}"#;
            write!(conn, "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", addr.port(), body.len()).unwrap();
            let mut response = Vec::new();
            let _ = conn.read_to_end(&mut response);
            response
        });
        let start = std::time::Instant::now();
        let pending = loop {
            match receiver.try_recv() {
                Ok(request) => break request,
                Err(tokio::sync::mpsc::error::TryRecvError::Empty)
                    if start.elapsed() < Duration::from_secs(3) =>
                {
                    std::thread::yield_now()
                }
                Err(err) => panic!("desktop request unavailable: {err:?}"),
            }
        };
        assert!(pending.is_live());
        runtime.shutdown().unwrap();
        assert!(!pending.is_live());
        assert!(!pending.reply(serde_json::json!({"secret":"must not be delivered"})));
        let response = request.join().unwrap();
        assert!(!String::from_utf8_lossy(&response).contains("must not be delivered"));
        assert!(std::net::TcpStream::connect(addr).is_err());
    }
    #[test]
    fn invalid_disabled_or_conflicting_config_fails_closed() {
        let (bridge, _receiver) = UiBridge::new();
        assert!(McpRuntime::start(McpConfig::default(), bridge.clone()).is_err());
        let mut config = config();
        config.allow_write = true;
        assert!(std::net::TcpStream::connect(config.bind_address()).is_err());
        config.allow_write = false;
        let held = std::net::TcpListener::bind(config.bind_address()).unwrap();
        assert!(McpRuntime::start(config.clone(), bridge.clone()).is_err());
        drop(held);
        drop(_receiver);
        assert!(McpRuntime::start(config, bridge).is_err());
    }
}
