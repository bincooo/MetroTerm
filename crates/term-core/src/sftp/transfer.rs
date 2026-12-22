//! SFTP file and directory transfers. No overwrite, no automatic retries.
//!
//! The destination is created immediately; cancellation or error may leave a
//! partial file. Dropping the receiver does not cancel the operation.
mod tree;

use super::{LISTING_SLOTS, MAX_PATH_BYTES, RemoteEntry, batch, open_client};
use crate::SharedSshLease;
use async_channel::Receiver;
use russh_sftp::{
    client::error::Error as SftpError,
    protocol::{FileAttributes, OpenFlags, StatusCode},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Debug)]
pub enum TransferRequest {
    Upload {
        local_file: PathBuf,
        remote_directory: String,
    },
    Download {
        remote_directory: String,
        remote_file: RemoteEntry,
        local_directory: PathBuf,
    },
    UploadDirectory {
        local_directory: PathBuf,
        remote_directory: String,
    },
    DownloadDirectory {
        remote_directory: String,
        remote_entry: RemoteEntry,
        local_directory: PathBuf,
    },
}

/// Atomic counters are best-effort progress, not proof of remote durability.
pub struct TransferHandle {
    pub received: Receiver<Result<u64, String>>,
    done_bytes: Arc<AtomicU64>,
    total_bytes: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
}
impl TransferHandle {
    #[must_use]
    pub fn transferred(&self) -> u64 {
        self.done_bytes.load(Ordering::Relaxed)
    }
    /// `None` until source metadata has been read; Some(0) is an empty file.
    #[must_use]
    pub fn total(&self) -> Option<u64> {
        match self.total_bytes.load(Ordering::Relaxed) {
            u64::MAX => None,
            value => Some(value),
        }
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}

/// Start a file or tree transfer. There are at most four concurrent SFTP jobs.
/// A stale lease or cancellation can interrupt a request after it reached the
/// server; the target may exist or be partial and must be inspected manually.
#[must_use]
pub fn start(lease: SharedSshLease, request: TransferRequest) -> TransferHandle {
    let done_bytes = Arc::new(AtomicU64::new(0));
    let total_bytes = Arc::new(AtomicU64::new(u64::MAX));
    let cancel = Arc::new(AtomicBool::new(false));
    let handle_done = done_bytes.clone();
    let handle_total = total_bytes.clone();
    let handle_cancel = cancel.clone();
    let received = super::spawn_sftp_task(
        &LISTING_SLOTS,
        "Too many SFTP operations are running; no transfer started.",
        move || async move {
            watch(&lease, &request, &done_bytes, &total_bytes, &cancel)
                .await
                .map_err(|error| {
                    anyhow::anyhow!(
                        "{error}; destination may be partial or may already exist; inspect it before retrying"
                    )
                })
        },
    );
    TransferHandle {
        received,
        done_bytes: handle_done,
        total_bytes: handle_total,
        cancel: handle_cancel,
    }
}

async fn watch(
    lease: &SharedSshLease,
    request: &TransferRequest,
    done: &AtomicU64,
    total: &AtomicU64,
    cancel: &AtomicBool,
) -> anyhow::Result<u64> {
    if cancel.load(Ordering::Acquire) {
        anyhow::bail!("Transfer cancelled");
    }
    if !lease.is_current() {
        anyhow::bail!("SSH session changed or disconnected");
    }
    let operation = transfer(lease, request, done, total);
    tokio::pin!(operation);
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    let mut last = tokio::time::Instant::now();
    let mut previous = 0;
    loop {
        tokio::select! {
            result = &mut operation => return result,
            _ = tick.tick() => {
                if cancel.load(Ordering::Acquire) { anyhow::bail!("Transfer cancelled"); }
                if !lease.is_current() { anyhow::bail!("SSH session changed or disconnected"); }
                let current = done.load(Ordering::Relaxed);
                if current != previous { previous = current; last = tokio::time::Instant::now(); }
                if last.elapsed() > Duration::from_secs(60) { anyhow::bail!("Transfer stalled for 60 seconds"); }
            }
        }
    }
}

fn local_source(path: &Path) -> std::io::Result<std::fs::File> {
    let before = std::fs::symlink_metadata(path)?;
    if !before.is_file() || before.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Upload supports regular files only",
        ));
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    #[cfg(not(any(unix, windows)))]
    return Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Safe upload is unsupported on this platform",
    ));
    let file = options.open(path)?;
    let after = file.metadata()?;
    if !after.is_file() {
        return Err(std::io::Error::other("Upload source changed type"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (before.dev(), before.ino()) != (after.dev(), after.ino()) {
            return Err(std::io::Error::other("Upload source changed"));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if after.file_attributes() & 0x400 != 0 {
            return Err(std::io::Error::other("Upload source is a reparse point"));
        }
    }
    Ok(file)
}

fn create_local(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn safe_local_component(name: &str, windows: bool) -> bool {
    if !batch::validate_name(name) {
        return false;
    }
    if !windows {
        return true;
    }
    if name
        .chars()
        .any(|c| matches!(c, '<' | '>' | ':' | '"' | '\\' | '|' | '?' | '*'))
        || name.ends_with(['.', ' '])
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    for prefix in ["COM", "LPT"] {
        if let Some(suffix) = stem.strip_prefix(prefix) {
            if matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            ) {
                return false;
            }
        }
    }
    true
}

fn file_name(path: &Path) -> anyhow::Result<&str> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| anyhow::anyhow!("Filename must be UTF-8"))?;
    if !batch::validate_name(name) {
        anyhow::bail!("Invalid filename");
    }
    Ok(name)
}

async fn transfer(
    lease: &SharedSshLease,
    request: &TransferRequest,
    done: &AtomicU64,
    total: &AtomicU64,
) -> anyhow::Result<u64> {
    let client = open_client(lease).await?;
    let transferred = match request {
        TransferRequest::UploadDirectory {
            local_directory,
            remote_directory,
        } => {
            tree::upload(
                &client,
                lease,
                local_directory,
                remote_directory,
                done,
                total,
            )
            .await?
        }
        TransferRequest::DownloadDirectory {
            remote_directory,
            remote_entry,
            local_directory,
        } => {
            tree::download(
                &client,
                lease,
                remote_directory,
                remote_entry,
                local_directory,
                done,
                total,
            )
            .await?
        }
        TransferRequest::Upload {
            local_file,
            remote_directory,
        } => {
            let name = file_name(local_file)?;
            if !batch::validate_path(remote_directory) {
                anyhow::bail!("Invalid remote directory path");
            }
            let source_path = local_file.clone();
            let source = tokio::task::spawn_blocking(move || local_source(&source_path)).await??;
            let before = source.metadata()?;
            let size = before.len();
            if size == u64::MAX {
                anyhow::bail!("File is too large");
            }
            total.store(size, Ordering::Relaxed);
            let directory = batch::verified_directory(&client, remote_directory).await?;
            let target = batch::join(&directory, name);
            if target.len() > MAX_PATH_BYTES {
                anyhow::bail!("Remote path is too long");
            }
            let mut attrs = FileAttributes::empty();
            attrs.permissions = Some(0o600);
            let dest = client
                .open(
                    target,
                    OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
                    attrs,
                )
                .await?
                .handle;
            let mut file = tokio::fs::File::from_std(source);
            let mut offset = 0u64;
            let mut buffer = vec![0u8; 32 * 1024];
            loop {
                let count = file.read(&mut buffer).await?;
                if count == 0 {
                    break;
                }
                let next = offset
                    .checked_add(count as u64)
                    .ok_or_else(|| anyhow::anyhow!("File size overflow"))?;
                if next > size {
                    anyhow::bail!("Upload source grew during transfer");
                }
                client
                    .write(dest.clone(), offset, buffer[..count].to_vec())
                    .await?;
                offset = next;
                done.store(offset, Ordering::Relaxed);
            }
            let after = file.metadata().await?;
            if offset != size
                || after.len() != size
                || before.modified().ok() != after.modified().ok()
            {
                anyhow::bail!("Upload source changed during transfer");
            }
            let target = client.fstat(dest.clone()).await?.attrs;
            if target.size.is_some_and(|actual| actual != size) {
                anyhow::bail!("Remote size did not match uploaded bytes");
            }
            client.close(dest).await?;
            offset
        }
        TransferRequest::Download {
            remote_directory,
            remote_file,
            local_directory,
        } => {
            if !safe_local_component(&remote_file.name, cfg!(windows))
                || !batch::validate_path(remote_directory)
                || !remote_file.regular
                || remote_file.symlink
            {
                anyhow::bail!("Download supports regular files only");
            }
            let size = remote_file
                .size
                .ok_or_else(|| anyhow::anyhow!("Remote size is unavailable"))?;
            if size == u64::MAX {
                anyhow::bail!("File is too large");
            }
            total.store(size, Ordering::Relaxed);
            let directory = batch::verified_directory(&client, remote_directory).await?;
            let source_path = batch::join(&directory, &remote_file.name);
            if source_path.len() > MAX_PATH_BYTES {
                anyhow::bail!("Remote path is too long");
            }
            let before = client.lstat(source_path.clone()).await?.attrs;
            if remote_file.mode.is_none()
                || remote_file.mode != before.permissions
                || remote_file.size != before.size
                || remote_file.modified != before.mtime
                || remote_file.uid != before.uid
                || remote_file.gid != before.gid
                || !before.is_regular()
            {
                anyhow::bail!("Remote file changed; refresh before retrying");
            }
            let source = batch::open_checked(&client, &source_path, &before).await?;
            let directory = tokio::fs::canonicalize(local_directory).await?;
            let target = directory.join(&remote_file.name);
            let local = tokio::task::spawn_blocking(move || create_local(&target)).await??;
            let mut file = tokio::fs::File::from_std(local);
            let mut offset = 0u64;
            loop {
                match client.read(source.clone(), offset, 32 * 1024).await {
                    Ok(data) => {
                        if data.data.is_empty() {
                            anyhow::bail!("Server returned empty file data");
                        }
                        let next = offset
                            .checked_add(data.data.len() as u64)
                            .ok_or_else(|| anyhow::anyhow!("File size overflow"))?;
                        if next > size {
                            anyhow::bail!("Remote file grew during transfer");
                        }
                        file.write_all(&data.data).await?;
                        offset = next;
                        done.store(offset, Ordering::Relaxed);
                    }
                    Err(SftpError::Status(status)) if status.status_code == StatusCode::Eof => {
                        break;
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            let after = client.fstat(source.clone()).await?.attrs;
            if offset != size || !batch::same_metadata(&before, &after) {
                anyhow::bail!("Remote file changed during transfer");
            }
            file.flush().await?;
            file.sync_all().await?;
            client.close(source).await?;
            offset
        }
    };
    client.close_session()?;
    Ok(transferred)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn destination_names_cannot_escape_windows_directory_or_open_devices() {
        for name in [
            "../x",
            "dir/file",
            "a\\b",
            "C:escape",
            "con",
            "NUL.txt",
            "lpt1",
            "COM¹.txt",
            "end.",
            "trail ",
            "bad?",
        ] {
            assert!(!safe_local_component(name, true), "{name}");
        }
        for name in ["report.txt", "normal", "安全.txt"] {
            assert!(safe_local_component(name, true));
        }
        assert!(safe_local_component("a\\b", false));
    }
    #[test]
    fn local_source_rejects_directory_and_conflicts() {
        let temp = tempfile::tempdir().unwrap();
        assert!(local_source(temp.path()).is_err());
        let path = temp.path().join("file");
        std::fs::write(&path, b"old").unwrap();
        assert!(create_local(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        #[cfg(unix)]
        {
            let link = temp.path().join("link");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(local_source(&link).is_err());
            assert!(create_local(&link).is_err());
        }
    }
}
