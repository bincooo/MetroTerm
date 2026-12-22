//! Raw TCP transport. Socket I/O runs on a dedicated cancellable worker.
//! DNS resolution and each connect attempt are kept off the terminal/UI thread.
use std::io::{Read, Write};
use std::net::{IpAddr, Shutdown, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use async_channel::{Receiver, Sender};

use crate::{ProxySpec, WorkerByteEvent, proxy, pty_io::emit, telnet::Telnet};
use term_vt::TerminalGridSize;

// System DNS can block even after a session is cancelled. Bound how many such
// calls can remain in flight; waiting for a permit remains cancellable.
const MAX_ACTIVE_RESOLVERS: usize = 4;
static RESOLVERS: ResolverLimit = ResolverLimit::new(MAX_ACTIVE_RESOLVERS);

struct ResolverLimit {
    active: parking_lot::Mutex<usize>,
    max: usize,
}
impl ResolverLimit {
    const fn new(max: usize) -> Self {
        Self {
            active: parking_lot::Mutex::new(0),
            max,
        }
    }
    fn acquire(&self, stop: &AtomicBool) -> std::io::Result<ResolverPermit<'_>> {
        loop {
            if stop.load(Ordering::Acquire) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "Connection cancelled",
                ));
            }
            {
                let mut active = self.active.lock();
                if *active < self.max {
                    *active += 1;
                    return Ok(ResolverPermit(self));
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}
struct ResolverPermit<'a>(&'a ResolverLimit);
impl Drop for ResolverPermit<'_> {
    fn drop(&mut self) {
        *self.0.active.lock() -= 1;
    }
}

const MAX_QUEUED_WRITES: usize = 64;
pub(super) const MAX_WRITE_BYTES: usize = 64 * 1024;

enum Command {
    Write(Vec<u8>),
    Resize(TerminalGridSize),
}

pub(super) struct TcpTransport {
    tx: Sender<Command>,
    cancelled: Arc<AtomicBool>,
    server_echo: Arc<AtomicBool>,
    telnet: bool,
}

impl TcpTransport {
    pub(super) fn start(
        host: String,
        port: u16,
        generation: u64,
        events: Sender<WorkerByteEvent>,
        proxy: ProxySpec,
        auth: Option<proxy::PromptContext>,
    ) -> Self {
        Self::start_mode(
            host,
            port,
            generation,
            events,
            None,
            String::new(),
            proxy,
            auth,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn start_telnet(
        host: String,
        port: u16,
        generation: u64,
        events: Sender<WorkerByteEvent>,
        size: TerminalGridSize,
        term: String,
        proxy: ProxySpec,
        auth: Option<proxy::PromptContext>,
    ) -> Self {
        Self::start_mode(
            host,
            port,
            generation,
            events,
            Some(size),
            term,
            proxy,
            auth,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn start_mode(
        host: String,
        port: u16,
        generation: u64,
        events: Sender<WorkerByteEvent>,
        size: Option<TerminalGridSize>,
        term: String,
        proxy: ProxySpec,
        auth: Option<proxy::PromptContext>,
    ) -> Self {
        let (tx, rx) = async_channel::bounded(MAX_QUEUED_WRITES);
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let server_echo = Arc::new(AtomicBool::new(false));
        let echo = server_echo.clone();
        thread::spawn(move || {
            run(
                host, port, generation, events, rx, stop, size, term, echo, proxy, auth,
            )
        });
        Self {
            tx,
            cancelled,
            server_echo,
            telnet: size.is_some(),
        }
    }
    pub(super) fn local_echo(&self, configured: bool) -> bool {
        configured && (!self.telnet || !self.server_echo.load(Ordering::Acquire))
    }
    pub(super) fn resize(&self, size: TerminalGridSize) -> anyhow::Result<()> {
        if self.telnet {
            self.tx.try_send(Command::Resize(size)).map_err(|_| {
                anyhow::anyhow!("Telnet resize queue is full or connection is closed")
            })?;
        }
        Ok(())
    }

    pub(super) fn send(&self, data: &[u8]) -> Result<(), &'static str> {
        if data.len() > MAX_WRITE_BYTES {
            return Err("TCP input exceeds the 64 KiB per-write limit; nothing was sent.");
        }
        self.tx
            .try_send(Command::Write(data.to_vec()))
            .map_err(|err| match err {
                async_channel::TrySendError::Full(_) => {
                    "TCP input queue is full; nothing was sent."
                }
                async_channel::TrySendError::Closed(_) => {
                    "TCP connection is closed; nothing was sent."
                }
            })
    }
}

impl Drop for TcpTransport {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.tx.close();
    }
}

#[allow(clippy::too_many_arguments)]
fn run(
    host: String,
    port: u16,
    generation: u64,
    events: Sender<WorkerByteEvent>,
    writes: Receiver<Command>,
    stop: Arc<AtomicBool>,
    size: Option<TerminalGridSize>,
    term: String,
    server_echo: Arc<AtomicBool>,
    proxy: ProxySpec,
    auth: Option<proxy::PromptContext>,
) {
    let mut telnet = size.map(|size| Telnet::new(size, term));
    let mut pending_cr_since = None::<std::time::Instant>;
    let mut replies = std::collections::VecDeque::<Vec<u8>>::new();
    let result = (|| {
        let credentials = auth.map(|auth| auth.request(&proxy, &stop)).transpose()?;
        let stream = proxy::connect(&proxy, &host, port, credentials.as_ref(), &stop)?;
        stream.set_nonblocking(true)?;
        Ok::<_, std::io::Error>(stream)
    })();
    let mut stream = match result {
        Ok(stream) => stream,
        Err(err) => {
            emit(
                &events,
                &stop,
                WorkerByteEvent::TcpError(generation, err.to_string()),
            );
            return;
        }
    };
    if !emit(&events, &stop, WorkerByteEvent::TcpConnected(generation)) {
        return;
    }
    let mut input_closed = false;
    let mut pending: Option<(Vec<u8>, usize)> = None;
    let mut buf = [0_u8; 16_384];
    while !stop.load(Ordering::Acquire) {
        let mut progress = false;
        if !input_closed && replies.is_empty() {
            match stream.read(&mut buf) {
                Ok(0) => {
                    input_closed = true;
                    if !emit(&events, &stop, WorkerByteEvent::TcpReadClosed(generation)) {
                        break;
                    }
                }
                Ok(n) => {
                    progress = true;
                    let output = if let Some(codec) = &mut telnet {
                        let (output, response) = codec.receive(&buf[..n]);
                        server_echo.store(codec.server_echo(), Ordering::Release);
                        if !response.is_empty() {
                            replies.push_back(response);
                        }
                        output
                    } else {
                        buf[..n].to_vec()
                    };
                    if !output.is_empty()
                        && !emit(
                            &events,
                            &stop,
                            WorkerByteEvent::PtyOutput(generation, output),
                        )
                    {
                        break;
                    }
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => {
                    emit(
                        &events,
                        &stop,
                        WorkerByteEvent::TcpError(generation, e.to_string()),
                    );
                    break;
                }
            }
        }
        if pending.is_none() {
            if let Some(response) = replies.pop_front() {
                pending = Some((response, 0));
            } else {
                match writes.try_recv() {
                    Ok(Command::Write(bytes)) => {
                        let encoded = if let Some(codec) = &mut telnet {
                            let result = codec.encode_input(&bytes);
                            pending_cr_since = codec.has_pending_cr().then(std::time::Instant::now);
                            result
                        } else {
                            bytes
                        };
                        if !encoded.is_empty() {
                            pending = Some((encoded, 0));
                        }
                    }
                    Ok(Command::Resize(size)) => {
                        if let Some(codec) = &mut telnet {
                            let bytes = codec.resize(size);
                            if !bytes.is_empty() {
                                pending = Some((bytes, 0));
                            }
                        }
                    }
                    Err(async_channel::TryRecvError::Closed) => break,
                    Err(async_channel::TryRecvError::Empty) => {
                        if pending_cr_since
                            .is_some_and(|since| since.elapsed() >= Duration::from_millis(12))
                        {
                            pending_cr_since = None;
                            if let Some(codec) = &mut telnet {
                                let bytes = codec.flush_input();
                                if !bytes.is_empty() {
                                    pending = Some((bytes, 0));
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some((bytes, offset)) = &mut pending {
            if *offset == bytes.len() {
                pending = None;
            } else {
                match stream.write(&bytes[*offset..]) {
                    Ok(0) => {
                        emit(
                            &events,
                            &stop,
                            WorkerByteEvent::TcpError(
                                generation,
                                "TCP socket stopped accepting data".into(),
                            ),
                        );
                        break;
                    }
                    Ok(n) => {
                        *offset += n;
                        progress = true;
                        if *offset == bytes.len() {
                            pending = None;
                        }
                    }
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => {
                        emit(
                            &events,
                            &stop,
                            WorkerByteEvent::TcpError(generation, e.to_string()),
                        );
                        break;
                    }
                }
            }
        }
        if !progress {
            thread::sleep(Duration::from_millis(4));
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

pub(super) fn connect(host: &str, port: u16, stop: &AtomicBool) -> std::io::Result<TcpStream> {
    if host.trim().is_empty() || port == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "TCP host and port are required",
        ));
    }
    if stop.load(Ordering::Acquire) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "Connection cancelled",
        ));
    }
    let addresses = if let Ok(ip) = host.parse::<IpAddr>() {
        vec![std::net::SocketAddr::new(ip, port)]
    } else {
        let _permit = RESOLVERS.acquire(stop)?;
        (host, port).to_socket_addrs()?.collect::<Vec<_>>()
    };
    let mut last_error = None;
    for address in addresses {
        if stop.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "Connection cancelled",
            ));
        }
        match TcpStream::connect_timeout(&address, Duration::from_secs(3)) {
            Ok(stream) => return Ok(stream),
            Err(err) => last_error = Some(err),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::AddrNotAvailable, "No addresses found")
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telnet_pseudo_server_negotiates_and_transfers_real_bytes() {
        use std::sync::mpsc;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (finish_tx, finish_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            // Split the first IAC across packets.
            socket.write_all(&[255]).unwrap();
            socket
                .write_all(&[253, 31, 255, 251, 1, 255, 253, 24])
                .unwrap();
            let mut initial = [0; 18];
            socket.read_exact(&mut initial).unwrap();
            assert_eq!(
                initial,
                [
                    255, 251, 31, 255, 250, 31, 0, 100, 0, 30, 255, 240, 255, 253, 1, 255, 251, 24
                ]
            );
            socket
                .write_all(&[255, 250, 24, 1, 255, 240, b'X', 255, 255, b'Y'])
                .unwrap();
            let mut terminal = [0; 20];
            socket.read_exact(&mut terminal).unwrap();
            assert_eq!(&terminal[..4], &[255, 250, 24, 0]);
            assert_eq!(&terminal[4..18], b"xterm-256color");
            assert_eq!(&terminal[18..], &[255, 240]);
            ready_tx.send(()).unwrap();
            let mut user = [0; 13];
            socket.read_exact(&mut user).unwrap();
            assert_eq!(
                user,
                [255, 250, 31, 0, 80, 0, 40, 255, 240, b'a', 255, 255, b'b']
            );
            finish_tx.send(()).unwrap();
        });
        let (events, rx) = async_channel::bounded(32);
        let transport = TcpTransport::start_telnet(
            "127.0.0.1".into(),
            port,
            7,
            events,
            TerminalGridSize::default(),
            "xterm-256color".into(),
            ProxySpec::None,
            None,
        );
        ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!transport.local_echo(true));
        let mut output = Vec::new();
        while output.len() < 3 {
            match rx.recv_blocking().unwrap() {
                WorkerByteEvent::PtyOutput(7, data) => output.extend(data),
                WorkerByteEvent::TcpConnected(7) => {}
                _ => panic!("unexpected transport event"),
            }
        }
        assert_eq!(output, [b'X', 255, b'Y']);
        transport
            .resize(TerminalGridSize {
                cols: 80,
                rows: 40,
                ..TerminalGridSize::default()
            })
            .unwrap();
        transport.send(&[b'a', 255, b'b']).unwrap();
        finish_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(transport);
        server.join().unwrap();
    }

    #[test]
    fn resolver_capacity_wait_is_cancellable_and_permits_are_released() {
        let limit = Arc::new(ResolverLimit::new(1));
        let stop = Arc::new(AtomicBool::new(false));
        let permit = limit.acquire(&stop).unwrap();
        let other_limit = limit.clone();
        let other_stop = stop.clone();
        let (ready, completed) = std::sync::mpsc::channel();
        let waiter = thread::spawn(move || {
            ready.send(()).unwrap();
            assert!(
                matches!(other_limit.acquire(&other_stop), Err(e) if e.kind() == std::io::ErrorKind::Interrupted)
            );
        });
        completed.recv_timeout(Duration::from_secs(1)).unwrap();
        stop.store(true, Ordering::Release);
        waiter.join().unwrap();
        drop(permit);
        assert_eq!(*limit.active.lock(), 0);
        assert!(limit.acquire(&AtomicBool::new(false)).is_ok());
    }

    #[test]
    fn hostname_lookup_connects_and_releases_permit() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stop = AtomicBool::new(false);
        let stream = connect("localhost", listener.local_addr().unwrap().port(), &stop).unwrap();
        let (peer, _) = listener.accept().unwrap();
        drop((stream, peer));
    }

    #[test]
    fn full_queue_rejects_whole_write_and_drop_closes_it() {
        let (tx, rx) = async_channel::bounded(MAX_QUEUED_WRITES);
        let cancelled = Arc::new(AtomicBool::new(false));
        let transport = TcpTransport {
            tx,
            cancelled: cancelled.clone(),
            server_echo: Arc::new(AtomicBool::new(false)),
            telnet: false,
        };
        for _ in 0..MAX_QUEUED_WRITES {
            transport.send(b"x").unwrap();
        }
        assert!(transport.send(b"reject").unwrap_err().contains("full"));
        assert_eq!(rx.len(), MAX_QUEUED_WRITES);
        drop(transport);
        assert!(cancelled.load(Ordering::Acquire));
        assert!(rx.is_closed());
    }
}
