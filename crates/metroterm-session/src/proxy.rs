//! Cancellable SOCKS5 and HTTP CONNECT handshakes. Destination names are sent
//! to the proxy without local DNS lookup; proxy failure never falls back direct.
use crate::{ProxySpec, tcp};
use base64::Engine as _;
use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// Ephemeral proxy credentials. Do not serialize or log this value.
pub struct ProxyCredentials {
    username: Zeroizing<String>,
    password: Zeroizing<String>,
}
impl ProxyCredentials {
    /// Construct from a zeroizing secret without copying it into ordinary storage.
    pub fn from_secret(username: String, password: Zeroizing<String>) -> Self {
        Self {
            username: Zeroizing::new(username),
            password,
        }
    }
    pub fn new(username: String, password: String) -> Self {
        Self {
            username: Zeroizing::new(username),
            password: Zeroizing::new(password),
        }
    }
}
/// Which saved proxy a credential belongs to. Separate scopes keep a global
/// proxy password from being read for a per-session proxy (or vice versa).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyScope {
    Global,
    Session,
}

/// Write a new, independent credential slot. Never call on a UI thread.
/// Returns only an opaque identifier; the password is stored exclusively by the OS.
pub fn save_global_password(
    spec: &ProxySpec,
    username: &str,
    secret: Zeroizing<String>,
) -> io::Result<String> {
    save_password(ProxyScope::Global, spec, username, secret)
}

/// Save a per-session proxy password in the OS credential store.
pub fn save_session_password(
    spec: &ProxySpec,
    username: &str,
    secret: Zeroizing<String>,
) -> io::Result<String> {
    save_password(ProxyScope::Session, spec, username, secret)
}

fn save_password(
    scope: ProxyScope,
    spec: &ProxySpec,
    username: &str,
    secret: Zeroizing<String>,
) -> io::Result<String> {
    validate_settings(spec, Some(username))?;
    if secret.is_empty()
        || secret.len() > 4096
        || matches!(spec, ProxySpec::Socks5 { .. }) && secret.len() > 255
        || matches!(spec, ProxySpec::HttpConnect { .. }) && secret.chars().any(char::is_control)
    {
        return Err(invalid(
            "Proxy password is required and must be at most 4096 bytes",
        ));
    }
    let spec = spec.clone();
    let username = username.to_owned();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("metroterm-proxy-save".into())
        .spawn(move || {
            let result = (|| {
                let mut bytes = [0u8; 16];
                getrandom::fill(&mut bytes)
                    .map_err(|_| failed("Could not allocate a credential identifier"))?;
                let id = crate::hex_encode(&bytes);
                let slot =
                    crate::credential_store::PasswordSlot::proxy(scope, &spec, &username, &id)
                        .map_err(|_| failed("System credential store is unavailable"))?;
                let _guard = crate::credential_store::KEYRING_CALL
                    .try_lock()
                    .map_err(|_| failed("System credential store is busy or unavailable"))?;
                slot.save(&secret).map_err(|_| {
                    failed("Could not save password in the system credential store")
                })?;
                Ok(id)
            })();
            if let Err(std::sync::mpsc::SendError(Ok(id))) = tx.send(result) {
                // The caller timed out. Best effort: remove the unreferenced unique slot.
                let _ = delete_password(scope, &spec, &username, &id);
            }
        })
        .map_err(|_| failed("Could not access the system credential store"))?;
    rx.recv_timeout(Duration::from_secs(15))
        .map_err(|_| failed("System credential store timed out or is unavailable"))?
}

/// Read a global credential on a worker thread; absence or errors must fail closed.
pub fn read_global_password(
    spec: &ProxySpec,
    username: &str,
    id: &str,
) -> io::Result<Zeroizing<String>> {
    read_password(ProxyScope::Global, spec, username, id)
}

/// Read a per-session proxy credential on a worker thread.
pub fn read_session_password(
    spec: &ProxySpec,
    username: &str,
    id: &str,
) -> io::Result<Zeroizing<String>> {
    read_password(ProxyScope::Session, spec, username, id)
}

fn read_password(
    scope: ProxyScope,
    spec: &ProxySpec,
    username: &str,
    id: &str,
) -> io::Result<Zeroizing<String>> {
    let slot = crate::credential_store::PasswordSlot::proxy(scope, spec, username, id)
        .map_err(|_| failed("Invalid or unavailable system proxy credential"))?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("metroterm-proxy-read".into())
        .spawn(move || {
            let result = (|| {
                let _guard = crate::credential_store::KEYRING_CALL
                    .try_lock()
                    .map_err(|_| failed("System credential store is busy or unavailable"))?;
                slot.read()
                    .map_err(|_| failed("System credential store is unavailable"))?
                    .ok_or_else(|| {
                        failed("Proxy password is missing from the system credential store")
                    })
            })();
            let _ = tx.send(result);
        })
        .map_err(|_| failed("Could not access the system credential store"))?;
    rx.recv_timeout(Duration::from_secs(15))
        .map_err(|_| failed("System credential store timed out or is unavailable"))?
}

/// Remove a superseded, unreferenced slot, on a worker thread.
pub fn delete_global_password(spec: &ProxySpec, username: &str, id: &str) -> io::Result<()> {
    delete_password(ProxyScope::Global, spec, username, id)
}

/// Remove a superseded per-session proxy slot, on a worker thread.
pub fn delete_session_password(spec: &ProxySpec, username: &str, id: &str) -> io::Result<()> {
    delete_password(ProxyScope::Session, spec, username, id)
}

fn delete_password(
    scope: ProxyScope,
    spec: &ProxySpec,
    username: &str,
    id: &str,
) -> io::Result<()> {
    let slot = crate::credential_store::PasswordSlot::proxy(scope, spec, username, id)
        .map_err(|_| failed("Invalid system proxy credential"))?;
    let _guard = crate::credential_store::KEYRING_CALL
        .try_lock()
        .map_err(|_| failed("System credential store is busy or unavailable"))?;
    slot.delete()
        .map_err(|_| failed("Could not remove system proxy credential"))
}

/// Read a stored proxy password (either scope) from a session worker.
pub(crate) async fn read_password_async(
    scope: ProxyScope,
    spec: &ProxySpec,
    username: &str,
    id: &str,
    owner: std::sync::Arc<std::sync::atomic::AtomicU64>,
    epoch: u64,
) -> io::Result<Zeroizing<String>> {
    let slot = crate::credential_store::PasswordSlot::proxy(scope, spec, username, id)
        .map_err(|_| failed("Invalid system proxy credential"))?;
    match crate::credential_store::call(slot, crate::credential_store::Action::Read, owner, epoch)
        .await
    {
        Ok(crate::credential_store::Outcome::Read(Some(value))) => Ok(value),
        _ => Err(failed(
            "Proxy password is missing or the system credential store is unavailable",
        )),
    }
}

pub(super) struct PromptContext {
    pub username: String,
    pub global_credential_id: Option<String>,
    pub session_credential_id: Option<String>,
    pub prompts: async_channel::Sender<crate::SessionPasswordPrompt>,
    pub epoch: u64,
    pub owner: std::sync::Arc<std::sync::atomic::AtomicU64>,
}
impl PromptContext {
    pub(super) fn request(
        self,
        spec: &ProxySpec,
        stop: &AtomicBool,
    ) -> io::Result<ProxyCredentials> {
        let proxy_host = match spec {
            ProxySpec::Socks5 { host, port } | ProxySpec::HttpConnect { host, port } => {
                format!("{host}:{port}")
            }
            ProxySpec::None => return Err(invalid("Proxy authentication requires a proxy")),
        };
        if self.username.is_empty()
            || self.username.len() > 255
            || self.username.chars().any(char::is_control)
        {
            return Err(invalid("Invalid proxy username"));
        }
        if self.global_credential_id.is_some() || self.session_credential_id.is_some() {
            let scope = if self.global_credential_id.is_some() {
                ProxyScope::Global
            } else {
                ProxyScope::Session
            };
            let id = self
                .global_credential_id
                .clone()
                .or_else(|| self.session_credential_id.clone())
                .expect("credential id present");
            let spec = spec.clone();
            let username = self.username.clone();
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            std::thread::Builder::new()
                .name("metroterm-proxy-keyring".into())
                .spawn(move || {
                    let _ = tx.send(read_password(scope, &spec, &username, &id));
                })
                .map_err(|_| failed("Could not access the system credential store"))?;
            let started = Instant::now();
            loop {
                if stop.load(Ordering::Acquire) || self.owner.load(Ordering::Acquire) != self.epoch
                {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "Proxy authentication cancelled",
                    ));
                }
                if started.elapsed() >= Duration::from_secs(15) {
                    return Err(failed("System credential store timed out"));
                }
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(result) => {
                        return result
                            .map(|secret| ProxyCredentials::from_secret(self.username, secret));
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        return Err(failed("System credential store is unavailable"));
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        }
        let (answer, response) = async_channel::bounded(1);
        self.prompts
            .try_send(crate::SessionPasswordPrompt {
                endpoint: None,
                attempt: 1,
                notice: None,
                kind: crate::SessionAuthPromptKind::ProxyPassword {
                    proxy_host,
                    username: self.username.clone(),
                },
                remember_password: false,
                answer,
                epoch: self.epoch,
                owner: self.owner.clone(),
            })
            .map_err(|_| failed("No available proxy authentication prompt"))?;
        loop {
            if stop.load(Ordering::Acquire) || self.owner.load(Ordering::Acquire) != self.epoch {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Proxy authentication cancelled",
                ));
            }
            match response.try_recv() {
                Ok(crate::SessionPasswordAnswer::Secret {
                    value,
                    remember: false,
                }) => return Ok(ProxyCredentials::from_secret(self.username, value)),
                Ok(_) => return Err(failed("Invalid proxy authentication response")),
                Err(async_channel::TryRecvError::Closed) => {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "Proxy authentication cancelled",
                    ));
                }
                Err(async_channel::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(10))
                }
            }
        }
    }
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
fn failed(message: &str) -> io::Error {
    io::Error::other(message)
}
fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 255
        && (host.parse::<IpAddr>().is_ok()
            || host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')))
}
/// Validate a saved proxy configuration without connecting or handling passwords.
pub fn validate_settings(spec: &ProxySpec, username: Option<&str>) -> io::Result<()> {
    let (host, port) = match spec {
        ProxySpec::None => {
            if username.is_some() {
                return Err(invalid("Proxy username requires a configured proxy"));
            }
            return Ok(());
        }
        ProxySpec::Socks5 { host, port } | ProxySpec::HttpConnect { host, port } => (host, *port),
    };
    if !valid_host(host) || port == 0 {
        return Err(invalid("Invalid proxy host or port"));
    }
    if let Some(user) = username {
        if user.is_empty()
            || user.len() > 255
            || user.chars().any(char::is_control)
            || matches!(spec, ProxySpec::HttpConnect { .. }) && user.contains(':')
        {
            return Err(invalid("Invalid proxy username"));
        }
    }
    Ok(())
}
fn check(stop: &AtomicBool, deadline: Instant) -> io::Result<()> {
    if stop.load(Ordering::Acquire) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Proxy connection cancelled",
        ))
    } else if Instant::now() >= deadline {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Proxy handshake timed out",
        ))
    } else {
        Ok(())
    }
}
fn transient(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}
fn read_exact(
    stream: &mut TcpStream,
    mut data: &mut [u8],
    stop: &AtomicBool,
    deadline: Instant,
) -> io::Result<()> {
    while !data.is_empty() {
        check(stop, deadline)?;
        match stream.read(data) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Proxy closed during handshake",
                ));
            }
            Ok(n) => data = &mut data[n..],
            Err(e) if transient(&e) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
fn write_all(
    stream: &mut TcpStream,
    mut data: &[u8],
    stop: &AtomicBool,
    deadline: Instant,
) -> io::Result<()> {
    while !data.is_empty() {
        check(stop, deadline)?;
        match stream.write(data) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "Proxy stopped accepting data",
                ));
            }
            Ok(n) => data = &data[n..],
            Err(e) if transient(&e) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
fn socks5(
    stream: &mut TcpStream,
    target: &str,
    port: u16,
    credentials: Option<&ProxyCredentials>,
    stop: &AtomicBool,
    deadline: Instant,
) -> io::Result<()> {
    let method = if credentials.is_some() { 2 } else { 0 };
    write_all(stream, &[5, 1, method], stop, deadline)?;
    let mut response = [0; 2];
    read_exact(stream, &mut response, stop, deadline)?;
    if response != [5, method] {
        return Err(failed(
            "SOCKS5 proxy rejected the required authentication method",
        ));
    }
    if let Some(creds) = credentials {
        let user = creds.username.as_bytes();
        let pass = creds.password.as_bytes();
        if user.is_empty() || user.len() > 255 || pass.is_empty() || pass.len() > 255 {
            return Err(invalid("SOCKS5 username and password must be 1–255 bytes"));
        }
        let mut auth = Zeroizing::new(Vec::with_capacity(user.len() + pass.len() + 3));
        auth.extend([1, user.len() as u8]);
        auth.extend(user);
        auth.push(pass.len() as u8);
        auth.extend(pass);
        write_all(stream, &auth, stop, deadline)?;
        read_exact(stream, &mut response, stop, deadline)?;
        if response != [1, 0] {
            return Err(failed("SOCKS5 authentication failed"));
        }
    }
    let mut req = vec![5, 1, 0];
    match target.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            req.push(1);
            req.extend(ip.octets());
        }
        Ok(IpAddr::V6(ip)) => {
            req.push(4);
            req.extend(ip.octets());
        }
        Err(_) => {
            req.extend([3, target.len() as u8]);
            req.extend(target.as_bytes());
        }
    }
    req.extend(port.to_be_bytes());
    write_all(stream, &req, stop, deadline)?;
    let mut head = [0; 4];
    read_exact(stream, &mut head, stop, deadline)?;
    if head[0] != 5 || head[2] != 0 {
        return Err(failed("Invalid SOCKS5 proxy response"));
    }
    if head[1] != 0 {
        return Err(failed(&format!(
            "SOCKS5 connection refused (code {})",
            head[1]
        )));
    }
    let len = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut n = [0];
            read_exact(stream, &mut n, stop, deadline)?;
            usize::from(n[0])
        }
        _ => return Err(failed("Invalid SOCKS5 address type")),
    };
    let mut bound = vec![0; len + 2];
    read_exact(stream, &mut bound, stop, deadline)?;
    Ok(())
}
fn http_connect(
    stream: &mut TcpStream,
    target: &str,
    port: u16,
    credentials: Option<&ProxyCredentials>,
    stop: &AtomicBool,
    deadline: Instant,
) -> io::Result<()> {
    let authority = if target.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("[{target}]:{port}")
    } else {
        format!("{target}:{port}")
    };
    let mut request = Zeroizing::new(format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n"
    ));
    if let Some(creds) = credentials {
        if creds.username.contains(':')
            || creds.username.chars().any(char::is_control)
            || creds.password.chars().any(char::is_control)
        {
            return Err(invalid("Invalid HTTP proxy credential"));
        }
        let plain = Zeroizing::new(format!("{}:{}", *creds.username, *creds.password));
        let encoded =
            Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(plain.as_bytes()));
        request.push_str("Proxy-Authorization: Basic ");
        request.push_str(&encoded);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    write_all(stream, request.as_bytes(), stop, deadline)?;
    // Read exactly through the header terminator; do not consume tunneled bytes.
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        if header.len() >= 16 * 1024 {
            return Err(failed("HTTP proxy response headers too large"));
        }
        let mut b = [0];
        read_exact(stream, &mut b, stop, deadline)?;
        header.push(b[0]);
    }
    let first = header.split(|&b| b == b'\n').next().unwrap_or_default();
    let line = std::str::from_utf8(first).map_err(|_| failed("Invalid HTTP proxy response"))?;
    let mut fields = line.split_ascii_whitespace();
    let version = fields.next().unwrap_or("");
    let status = fields.next().unwrap_or("");
    if !matches!(version, "HTTP/1.0" | "HTTP/1.1")
        || status.len() != 3
        || !status.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(failed("Invalid HTTP proxy response status"));
    }
    if !status.starts_with('2') {
        return Err(failed(&format!(
            "HTTP proxy refused CONNECT (status {status})"
        )));
    }
    Ok(())
}
/// Open a direct or proxied TCP stream. Credentials are never retained.
/// HTTP Basic and SOCKS username/password are plaintext to the proxy itself;
/// use a trusted network. Only the proxy hostname is resolved locally.
pub fn connect(
    spec: &ProxySpec,
    target: &str,
    port: u16,
    credentials: Option<&ProxyCredentials>,
    stop: &AtomicBool,
) -> io::Result<TcpStream> {
    let (proxy_host, proxy_port) = match spec {
        ProxySpec::None => {
            if credentials.is_some() {
                return Err(invalid("Proxy credentials supplied without a proxy"));
            }
            return tcp::connect(target, port, stop);
        }
        ProxySpec::Socks5 { host, port } | ProxySpec::HttpConnect { host, port } => (host, *port),
    };
    if !valid_host(target) || port == 0 {
        return Err(invalid("Invalid destination host or port"));
    }
    if !valid_host(proxy_host) || proxy_port == 0 {
        return Err(invalid("Invalid proxy host or port"));
    }
    let mut stream = tcp::connect(proxy_host, proxy_port, stop)?;
    stream.set_read_timeout(Some(Duration::from_millis(100)))?;
    stream.set_write_timeout(Some(Duration::from_millis(100)))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    match spec {
        ProxySpec::Socks5 { .. } => socks5(&mut stream, target, port, credentials, stop, deadline)?,
        ProxySpec::HttpConnect { .. } => {
            http_connect(&mut stream, target, port, credentials, stop, deadline)?
        }
        ProxySpec::None => unreachable!(),
    }
    check(stop, deadline)?;
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn validates_saved_proxy_settings_without_passwords() {
        let http = ProxySpec::HttpConnect {
            host: "proxy.example".into(),
            port: 8080,
        };
        assert!(validate_settings(&http, Some("alice")).is_ok());
        assert!(validate_settings(&http, Some("alice:secret")).is_err());
        assert!(validate_settings(&http, Some("")).is_err());
        assert!(validate_settings(&ProxySpec::None, Some("alice")).is_err());
        assert!(
            validate_settings(
                &ProxySpec::Socks5 {
                    host: "bad host".into(),
                    port: 1080
                },
                None
            )
            .is_err()
        );
        assert!(
            validate_settings(
                &ProxySpec::Socks5 {
                    host: "::1".into(),
                    port: 0
                },
                None
            )
            .is_err()
        );
    }
    #[test]
    fn socks5_auth_and_remote_dns_preserve_tunneled_bytes() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut greeting = [0; 3];
            socket.read_exact(&mut greeting).unwrap();
            assert_eq!(greeting, [5, 1, 2]);
            socket.write_all(&[5, 2]).unwrap();
            let mut auth = [0; 11];
            socket.read_exact(&mut auth).unwrap();
            assert_eq!(
                auth,
                [1, 4, b'u', b's', b'e', b'r', 4, b'p', b'a', b's', b's']
            );
            socket.write_all(&[1, 0]).unwrap();
            let mut head = [0; 5];
            socket.read_exact(&mut head).unwrap();
            assert_eq!(&head[..4], &[5, 1, 0, 3]);
            let mut dest = vec![0; head[4] as usize + 2];
            socket.read_exact(&mut dest).unwrap();
            assert_eq!(&dest[..dest.len() - 2], b"unresolvable.invalid");
            assert_eq!(&dest[dest.len() - 2..], &2222_u16.to_be_bytes());
            socket.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 1]).unwrap();
            socket.write_all(b"TUNNEL").unwrap();
        });
        let creds = ProxyCredentials::new("user".into(), "pass".into());
        let spec = ProxySpec::Socks5 {
            host: "127.0.0.1".into(),
            port,
        };
        let mut stream = connect(
            &spec,
            "unresolvable.invalid",
            2222,
            Some(&creds),
            &AtomicBool::new(false),
        )
        .unwrap();
        let mut output = [0; 6];
        stream.read_exact(&mut output).unwrap();
        assert_eq!(&output, b"TUNNEL");
        server.join().unwrap();
    }
    #[test]
    fn http_connect_auth_and_ipv6_leave_data_unread() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut b = [0];
                socket.read_exact(&mut b).unwrap();
                request.push(b[0]);
            }
            let text = std::str::from_utf8(&request).unwrap();
            assert!(text.starts_with("CONNECT [::1]:443 HTTP/1.1\r\nHost: [::1]:443\r\n"));
            assert!(text.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
            socket
                .write_all(b"HTTP/1.1 200 Connection established\r\n\r\nXYZ")
                .unwrap();
        });
        let creds = ProxyCredentials::new("user".into(), "pass".into());
        let spec = ProxySpec::HttpConnect {
            host: "127.0.0.1".into(),
            port,
        };
        let mut stream = connect(&spec, "::1", 443, Some(&creds), &AtomicBool::new(false)).unwrap();
        let mut data = [0; 3];
        stream.read_exact(&mut data).unwrap();
        assert_eq!(&data, b"XYZ");
        server.join().unwrap();
    }
    #[test]
    fn failures_do_not_fall_back_and_handshake_is_cancellable() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut greeting = [0; 3];
            socket.read_exact(&mut greeting).unwrap();
            socket.write_all(&[5, 0xff]).unwrap();
        });
        let spec = ProxySpec::Socks5 {
            host: "127.0.0.1".into(),
            port,
        };
        let result = connect(&spec, "127.0.0.1", 42, None, &AtomicBool::new(false));
        assert!(result.is_err());
        server.join().unwrap();
        assert!(connect(&spec, "evil\r\nheader", 80, None, &AtomicBool::new(false)).is_err());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut b = [0; 3];
            socket.read_exact(&mut b).unwrap();
            tx.send(()).unwrap();
            thread::sleep(Duration::from_millis(500));
        });
        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = stop.clone();
        let client = thread::spawn(move || {
            connect(
                &ProxySpec::Socks5 {
                    host: "127.0.0.1".into(),
                    port,
                },
                "target.invalid",
                80,
                None,
                &stop_worker,
            )
        });
        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        stop.store(true, Ordering::Release);
        assert_eq!(
            client.join().unwrap().unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        server.join().unwrap();
    }
}
