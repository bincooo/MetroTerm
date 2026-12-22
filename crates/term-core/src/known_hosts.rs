//! Application-managed SSH host pins used by the desktop transport.
//!
//! The store accepts exact hosts only, not wildcards, revocations or host
//! certificates. Unix uses its own OpenSSH-style file; Windows uses one local
//! system credential per endpoint. Neither reads ~/.ssh/known_hosts.
use ssh_key::{HashAlg, PublicKey};
#[cfg(not(windows))]
use std::fs::{self, File, OpenOptions};
use std::io;
#[cfg(not(windows))]
use std::io::{Read, Write};
use std::net::IpAddr;
#[cfg(not(windows))]
use std::path::Path;
use std::path::PathBuf;

#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostIdentity {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verification {
    Known,
    Unknown(HostIdentity),
    Changed {
        offered: HostIdentity,
        known_fingerprint: String,
    },
}

/// Unix assumes the parent is not maliciously modified by the same user and
/// uses a stable lock file. Windows uses the user credential store and a named
/// cross-session mutex. Other processes under the same account are trusted.
pub struct KnownHosts {
    directory: PathBuf,
}
impl KnownHosts {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    #[cfg(not(windows))]
    pub fn verify(&self, host: &str, port: u16, key: &PublicKey) -> io::Result<Verification> {
        let host = normalize_host(host, port)?;
        let _lock = self.lock()?;
        let entries = self.read_entries()?;
        Ok(verify_entries(&entries, host, port, key))
    }

    /// Call only after the user independently approves the exact presented key.
    /// Rechecks under the lock so two concurrent prompts cannot overwrite trust.
    #[cfg(not(windows))]
    pub fn accept(&self, host: &str, port: u16, key: &PublicKey) -> io::Result<Verification> {
        let host = normalize_host(host, port)?;
        let _lock = self.lock()?;
        let mut entries = self.read_entries()?;
        match verify_entries(&entries, host.clone(), port, key) {
            Verification::Known => Ok(Verification::Known),
            changed @ Verification::Changed { .. } => Ok(changed),
            Verification::Unknown(_) => {
                entries.push((host, port, key.clone()));
                self.write_entries(&entries)?;
                Ok(Verification::Known)
            }
        }
    }

    #[cfg(windows)]
    pub fn verify(&self, host: &str, port: u16, key: &PublicKey) -> io::Result<Verification> {
        windows::verify(&self.directory, host, port, key, false)
    }

    /// Rechecks the trust entry while holding the shared Windows mutex.
    #[cfg(windows)]
    pub fn accept(&self, host: &str, port: u16, key: &PublicKey) -> io::Result<Verification> {
        windows::verify(&self.directory, host, port, key, true)
    }

    #[cfg(unix)]
    fn lock(&self) -> io::Result<File> {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
        match fs::DirBuilder::new().mode(0o700).create(&self.directory) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let meta = fs::symlink_metadata(&self.directory)?;
        // SAFETY: geteuid has no preconditions.
        if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "SSH trust directory is not private and owned by the current user",
            ));
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(self.directory.join("known_hosts.lock"))?;
        check_file(&lock)?;
        lock.lock()?;
        Ok(lock)
    }
    #[cfg(not(any(unix, windows)))]
    fn lock(&self) -> io::Result<File> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "SSH host trust storage is not yet available on this platform",
        ))
    }

    #[cfg(not(windows))]
    fn read_entries(&self) -> io::Result<Vec<(String, u16, PublicKey)>> {
        let path = self.directory.join("known_hosts");
        let mut f = match open_read(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        check_file(&f)?;
        if f.metadata()?.len() > MAX_FILE_BYTES {
            return Err(invalid("SSH host trust file is too large"));
        }
        let mut content = String::new();
        (&mut f)
            .take(MAX_FILE_BYTES + 1)
            .read_to_string(&mut content)?;
        if content.len() as u64 > MAX_FILE_BYTES {
            return Err(invalid("SSH host trust file is too large"));
        }
        let mut entries = Vec::new();
        for line in content.lines() {
            if line.is_empty() {
                continue;
            }
            let (endpoint, key_text) = line
                .split_once(' ')
                .ok_or_else(|| invalid("Malformed SSH host trust entry"))?;
            let (host, port) = parse_endpoint(endpoint)?;
            let key = PublicKey::from_openssh(key_text)
                .map_err(|_| invalid("Malformed SSH public key"))?;
            if entries.iter().any(|(h, p, _)| h == &host && *p == port) {
                return Err(invalid("Duplicate SSH host trust entry"));
            }
            entries.push((host, port, key));
        }
        Ok(entries)
    }
    #[cfg(not(windows))]
    fn write_entries(&self, entries: &[(String, u16, PublicKey)]) -> io::Result<()> {
        let mut output = String::new();
        for (host, port, key) in entries {
            let encoded = key
                .to_openssh()
                .map_err(|_| invalid("Cannot encode SSH public key"))?;
            // Comments are deliberately excluded; they are not part of a host key.
            let mut parts = encoded.split_whitespace();
            let algorithm = parts
                .next()
                .ok_or_else(|| invalid("Cannot encode SSH key algorithm"))?;
            let data = parts
                .next()
                .ok_or_else(|| invalid("Cannot encode SSH key data"))?;
            output.push_str(&format!("[{}]:{} {} {}\n", host, port, algorithm, data));
        }
        if output.len() as u64 > MAX_FILE_BYTES {
            return Err(invalid("SSH host trust file is too large"));
        }
        let mut temp = tempfile::NamedTempFile::new_in(&self.directory)?;
        temp.write_all(output.as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist(self.directory.join("known_hosts"))
            .map_err(|e| e.error)?;
        File::open(&self.directory)?.sync_all()?;
        Ok(())
    }
}

#[cfg(unix)]
fn open_read(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
}
#[cfg(not(any(unix, windows)))]
fn open_read(path: &Path) -> io::Result<File> {
    File::open(path)
}
#[cfg(unix)]
fn check_file(file: &File) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    // SAFETY: geteuid has no preconditions.
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o022 != 0
        || metadata.nlink() != 1
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Unsafe SSH host trust file",
        ));
    }
    Ok(())
}
#[cfg(not(any(unix, windows)))]
fn check_file(_: &File) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn normalize_host(host: &str, port: u16) -> io::Result<String> {
    if port == 0 || host.is_empty() || host.len() > 253 {
        return Err(invalid("Invalid SSH host or port"));
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(ip.to_string());
    }
    if !host.is_ascii()
        || !host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
    {
        return Err(invalid("Invalid SSH hostname"));
    }
    Ok(host.to_ascii_lowercase())
}
#[cfg(not(windows))]
fn parse_endpoint(value: &str) -> io::Result<(String, u16)> {
    let rest = value
        .strip_prefix('[')
        .ok_or_else(|| invalid("Invalid host trust endpoint"))?;
    let (host, port) = rest
        .rsplit_once("]:")
        .ok_or_else(|| invalid("Invalid host trust endpoint"))?;
    let port = port
        .parse::<u16>()
        .map_err(|_| invalid("Invalid host trust port"))?;
    let normalized = normalize_host(host, port)?;
    if normalized != host {
        return Err(invalid("Noncanonical host trust entry"));
    }
    Ok((normalized, port))
}
fn identity(host: String, port: u16, key: &PublicKey) -> HostIdentity {
    HostIdentity {
        host,
        port,
        algorithm: key.algorithm().to_string(),
        fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
    }
}
fn verify_entries(
    entries: &[(String, u16, PublicKey)],
    host: String,
    port: u16,
    key: &PublicKey,
) -> Verification {
    match entries.iter().find(|(h, p, _)| *h == host && *p == port) {
        None => Verification::Unknown(identity(host, port, key)),
        Some((_, _, old)) if old.key_data() == key.key_data() => Verification::Known,
        Some((_, _, old)) => Verification::Changed {
            offered: identity(host, port, key),
            known_fingerprint: old.fingerprint(HashAlg::Sha256).to_string(),
        },
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::{Arc, Barrier};
    use std::thread;

    fn key(n: u8) -> PublicKey {
        let text = match n {
            1 => "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILM+rvN+ot98qgEN796jTiQfZfG1KaT0PtFDJ/XFSqti",
            _ => "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAM+rvN+ot98qgEN796jTiQfZfG1KaT0PtFDJ/XFSqti",
        };
        PublicKey::from_openssh(text).unwrap()
    }
    #[test]
    fn verifies_unknown_approved_and_changed_keys_with_separate_ports() {
        let dir = tempfile::tempdir().unwrap();
        let store = KnownHosts::new(dir.path().join("ssh"));
        let offered = store.verify("EXAMPLE.org", 22, &key(1)).unwrap();
        match offered {
            Verification::Unknown(identity) => {
                assert_eq!(identity.host, "example.org");
                assert_eq!(identity.port, 22);
                assert_eq!(identity.algorithm, "ssh-ed25519");
                assert!(identity.fingerprint.starts_with("SHA256:"));
            }
            _ => panic!("expected unknown"),
        }
        assert_eq!(
            store.accept("example.org", 22, &key(1)).unwrap(),
            Verification::Known
        );
        assert_eq!(
            store.verify("EXAMPLE.ORG", 22, &key(1)).unwrap(),
            Verification::Known
        );
        assert!(matches!(
            store.verify("example.org", 22, &key(2)).unwrap(),
            Verification::Changed { .. }
        ));
        assert!(matches!(
            store.accept("example.org", 22, &key(2)).unwrap(),
            Verification::Changed { .. }
        ));
        assert!(matches!(
            store.verify("example.org", 2222, &key(2)).unwrap(),
            Verification::Unknown(_)
        ));
        assert_eq!(
            store.accept("example.org", 2222, &key(2)).unwrap(),
            Verification::Known
        );
        assert_eq!(
            store.verify("example.org", 22, &key(1)).unwrap(),
            Verification::Known
        );
        let mode = fs::metadata(dir.path().join("ssh/known_hosts"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    #[test]
    fn concurrent_approvals_recheck_under_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ssh");
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let barrier = Arc::new(Barrier::new(3));
        let threads: Vec<_> = (1..=2)
            .map(|i| {
                let path = path.clone();
                let barrier = barrier.clone();
                thread::spawn(move || {
                    barrier.wait();
                    KnownHosts::new(path).accept("host", 22, &key(i)).unwrap()
                })
            })
            .collect();
        barrier.wait();
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Verification::Known))
                .count(),
            1
        );
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Verification::Changed { .. }))
                .count(),
            1
        );
    }
    #[test]
    fn concurrent_writes_preserve_distinct_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ssh");
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let barrier = Arc::new(Barrier::new(9));
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let path = path.clone();
                let barrier = barrier.clone();
                thread::spawn(move || {
                    barrier.wait();
                    KnownHosts::new(path)
                        .accept(&format!("host{i}"), 2222, &key(1))
                        .unwrap()
                })
            })
            .collect();
        barrier.wait();
        for thread in threads {
            assert_eq!(thread.join().unwrap(), Verification::Known);
        }
        let store = KnownHosts::new(path);
        for i in 0..8 {
            assert_eq!(
                store.verify(&format!("host{i}"), 2222, &key(1)).unwrap(),
                Verification::Known
            );
        }
    }

    #[test]
    fn multiprocess_store_writer() {
        let Some(path) = std::env::var_os("METROTERM_TEST_TRUST_DIR") else {
            return;
        };
        let host = std::env::var("METROTERM_TEST_TRUST_HOST").unwrap();
        let store = KnownHosts::new(path);
        assert_eq!(
            store.accept(&host, 2222, &key(1)).unwrap(),
            Verification::Known
        );
    }

    #[test]
    fn separate_processes_coordinate_on_stable_lock_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ssh");
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let binary = std::env::current_exe().unwrap();
        let mut processes = Vec::new();
        for i in 0..8 {
            processes.push(
                std::process::Command::new(&binary)
                    .args(["--exact", "known_hosts::tests::multiprocess_store_writer"])
                    .env("METROTERM_TEST_TRUST_DIR", &path)
                    .env("METROTERM_TEST_TRUST_HOST", format!("process{i}"))
                    .stdout(std::process::Stdio::null())
                    .spawn()
                    .unwrap(),
            );
        }
        for mut process in processes {
            assert!(process.wait().unwrap().success());
        }
        let store = KnownHosts::new(path);
        for i in 0..8 {
            assert_eq!(
                store.verify(&format!("process{i}"), 2222, &key(1)).unwrap(),
                Verification::Known
            );
        }
    }

    #[test]
    fn invalid_or_unsafe_storage_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ssh");
        let store = KnownHosts::new(&path);
        assert!(store.verify("host\nattacker", 22, &key(1)).is_err());
        assert!(store.verify("host", 0, &key(1)).is_err());
        store.verify("host", 22, &key(1)).unwrap();
        let target = dir.path().join("target");
        fs::write(&target, b"untouched").unwrap();
        symlink(&target, path.join("known_hosts")).unwrap();
        assert!(store.verify("host", 22, &key(1)).is_err());
        assert!(store.accept("host", 22, &key(1)).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"untouched");
        fs::remove_file(path.join("known_hosts")).unwrap();
        fs::write(path.join("known_hosts"), "malformed\n").unwrap();
        assert!(store.verify("host", 22, &key(1)).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(store.verify("host", 22, &key(1)).is_err());
    }
    #[test]
    fn ipv6_is_canonical_and_separate_from_another_port() {
        let dir = tempfile::tempdir().unwrap();
        let store = KnownHosts::new(dir.path().join("ssh"));
        store.accept("2001:0db8::1", 2222, &key(1)).unwrap();
        assert_eq!(
            store.verify("2001:db8:0:0:0:0:0:1", 2222, &key(1)).unwrap(),
            Verification::Known
        );
        assert!(matches!(
            store.verify("2001:db8::1", 22, &key(1)).unwrap(),
            Verification::Unknown(_)
        ));
    }
}
