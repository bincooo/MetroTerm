//! Per-user desktop instance guard. Offline CLI modes intentionally bypass it.
use anyhow::{Context, Result};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub struct PrimaryInstance {
    _lock: File,
    listener: UnixListener,
    socket: PathBuf,
}

impl PrimaryInstance {
    /// None means an existing instance received the activation request.
    pub fn acquire() -> Result<Option<Self>> {
        // SAFETY: `geteuid` 是无参数、只读的系统调用，返回当前进程的有效用户 ID，
        // 不涉及指针或内存访问，任何线程上下文调用均安全。
        let uid = unsafe { libc::geteuid() };
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(format!("/tmp/metroterm-{uid}")));
        let dir = base.join("metroterm-gpui");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .with_context(|| format!("create instance directory {}", dir.display()))?;
        let meta = fs::symlink_metadata(&dir)?;
        use std::os::unix::fs::MetadataExt;
        anyhow::ensure!(
            meta.is_dir() && meta.uid() == uid && meta.permissions().mode() & 0o077 == 0,
            "instance directory must be owned by the user and private"
        );
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(dir.join("instance.lock"))?;
        let socket = dir.join("activate.sock");
        // SAFETY: `lock.as_raw_fd()` 是仍存活的已打开文件 fd；`flock` 只对该 fd 加锁，
        // 不涉及指针。返回值仅用于判断是否获得锁，未获得时由下方分支处理错误。
        let acquired = unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
        if !acquired {
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::WouldBlock {
                return Err(err.into());
            }
            // The first process may have the lock but not have bound its socket yet.
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                if UnixStream::connect(&socket).is_ok() {
                    return Ok(None);
                }
                if Instant::now() >= until {
                    anyhow::bail!("existing instance did not respond to activation request");
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        if socket.exists() {
            fs::remove_file(&socket)?;
        }
        let listener = UnixListener::bind(&socket).context("bind activation socket")?;
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        Ok(Some(Self {
            _lock: lock,
            listener,
            socket,
        }))
    }

    pub fn requested(&self) -> bool {
        let mut requested = false;
        while self.listener.accept().is_ok() {
            requested = true;
        }
        requested
    }
}

impl Drop for PrimaryInstance {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
    }
}
