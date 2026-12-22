//! SFTP on a current, already-authenticated SSH lease.
//! Each request opens a separate subsystem channel; it never reconnects or falls
//! back to the local filesystem.
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_channel::Receiver;
use russh::ChannelMsg;
use russh_sftp::{
    client::{Config, RawSftpSession, error::Error as SftpError},
    protocol::{SftpString, StatusCode},
};
use tokio::sync::Semaphore;

use crate::SharedSshLease;
pub mod batch;
mod links;
#[cfg(test)]
mod links_tests;
pub mod transfer;
mod tree;

const MAX_ENTRIES: usize = 10_000;
const MAX_PATH_BYTES: usize = 4096;
static LISTING_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();

/// Spawn one bounded SFTP operation on the shared SSH runtime.
fn spawn_sftp_task<T, F, Fut>(
    slots: &'static OnceLock<Arc<Semaphore>>,
    busy_message: &'static str,
    task: F,
) -> Receiver<Result<T, String>>
where
    T: Send + 'static,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
{
    let (tx, rx) = async_channel::bounded(1);
    let runtime = match crate::ssh_pool::runtime() {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = tx.try_send(Err(error.to_string()));
            return rx;
        }
    };
    runtime.spawn(async move {
        let slots = slots.get_or_init(|| Arc::new(Semaphore::new(4))).clone();
        let result = match slots.try_acquire_owned() {
            Ok(_permit) => task().await.map_err(|error| error.to_string()),
            Err(_) => Err(busy_message.to_owned()),
        };
        let _ = tx.send(result).await;
    });
    rx
}

/// SFTP paths are bytes on the wire; never operate on a lossy-decoded name.
fn utf8_path(value: SftpString) -> anyhow::Result<String> {
    value
        .into_string()
        .map_err(|_| anyhow::anyhow!("SFTP server returned a non-UTF-8 path or name"))
}

/// Protocol metadata is optional; a missing field is not silently treated as zero.
#[derive(Clone, Debug)]
pub struct RemoteEntry {
    pub name: String,
    pub directory: bool,
    pub symlink: bool,
    pub regular: bool,
    pub size: Option<u64>,
    pub mode: Option<u32>,
    pub modified: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct RemoteDirectory {
    pub path: String,
    pub entries: Vec<RemoteEntry>,
}

/// Dispatch a bounded listing using the shared SSH runtime. A stale lease,
/// disconnect, server error, excessive directory, or timeout is reported.
#[must_use]
pub fn list_directory(
    lease: SharedSshLease,
    path: String,
) -> Receiver<Result<RemoteDirectory, String>> {
    spawn_sftp_task(
        &LISTING_SLOTS,
        "Too many SFTP directory requests are running",
        move || async move { listing_with_lease(&lease, &path).await },
    )
}

async fn listing_with_lease(lease: &SharedSshLease, path: &str) -> anyhow::Result<RemoteDirectory> {
    if path.len() > MAX_PATH_BYTES || path.chars().any(char::is_control) {
        anyhow::bail!("Invalid SFTP path");
    }
    let path = if path.is_empty() { "." } else { path };
    single_op(lease, "SFTP directory request timed out", || {
        list_inner(lease, path)
    })
    .await
}

async fn open_client(lease: &SharedSshLease) -> anyhow::Result<RawSftpSession> {
    let mut channel = lease.open_session().await?;
    channel.request_subsystem(true, "sftp").await?;
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => break,
            Some(ChannelMsg::Failure) => anyhow::bail!("The server refused the SFTP subsystem"),
            None => anyhow::bail!("The SSH channel closed before SFTP started"),
            _ => {}
        }
    }
    let client = RawSftpSession::new_with_config(channel.into_stream(), Config::default());
    client.init().await?;
    Ok(client)
}

/// Resolve a remote path to the server's canonical form; never lossy-decode it.
async fn canonical_path(client: &RawSftpSession, path: &str) -> anyhow::Result<String> {
    utf8_path(
        client
            .realpath(path)
            .await?
            .files
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("SFTP server returned no canonical path"))?
            .filename,
    )
}

async fn list_inner(lease: &SharedSshLease, path: &str) -> anyhow::Result<RemoteDirectory> {
    let client = open_client(lease).await?;
    let resolved = canonical_path(&client, path).await?;
    if resolved.len() > MAX_PATH_BYTES
        || !resolved.starts_with('/')
        || resolved.chars().any(char::is_control)
    {
        anyhow::bail!("SFTP server returned an invalid canonical path");
    }
    let handle = client.opendir(resolved.clone()).await?.handle;
    let mut entries = Vec::new();
    loop {
        match client.readdir(handle.clone()).await {
            Ok(batch) => {
                for file in batch.files {
                    let name = utf8_path(file.filename)?;
                    if name == "." || name == ".." {
                        continue;
                    }
                    if name.is_empty()
                        || name.contains('/')
                        || name.chars().any(char::is_control)
                        || name.len() > MAX_PATH_BYTES
                    {
                        anyhow::bail!("SFTP server returned an invalid filename");
                    }
                    if entries.len() == MAX_ENTRIES {
                        anyhow::bail!("SFTP directory exceeds the 10000-entry limit");
                    }
                    entries.push(RemoteEntry {
                        name,
                        directory: file.attrs.is_dir(),
                        symlink: file.attrs.is_symlink(),
                        regular: file.attrs.is_regular(),
                        size: file.attrs.size,
                        mode: file.attrs.permissions,
                        modified: file.attrs.mtime,
                        uid: file.attrs.uid,
                        gid: file.attrs.gid,
                    });
                }
            }
            Err(SftpError::Status(status)) if status.status_code == StatusCode::Eof => break,
            Err(error) => return Err(error.into()),
        }
    }
    client.close(handle).await?;
    client.close_session()?;
    Ok(RemoteDirectory {
        path: resolved,
        entries,
    })
}

/// Create one directory inside `directory`. Same guard rails as the other
/// remote operations: bounded path, current lease, deadline.
#[must_use]
pub fn create_folder(
    lease: SharedSshLease,
    directory: String,
    name: String,
) -> Receiver<Result<(), String>> {
    spawn_sftp_task(
        &LISTING_SLOTS,
        "Too many SFTP operations are running.",
        move || async move {
            let inner = lease.clone();
            single_op(&lease, "SFTP operation timed out", move || async move {
                if !batch::validate_path(&directory) || !batch::validate_name(&name) {
                    anyhow::bail!("Invalid folder name");
                }
                let client = open_client(&inner).await?;
                if directory_changed(&client, &directory).await? {
                    anyhow::bail!("The remote directory changed; refresh before retrying");
                }
                let path = batch::join(&directory, &name);
                match client.lstat(path.clone()).await {
                    Ok(_) => anyhow::bail!("Destination already exists"),
                    Err(SftpError::Status(status))
                        if status.status_code == StatusCode::NoSuchFile => {}
                    Err(error) => return Err(error.into()),
                }
                let mut attrs = russh_sftp::protocol::FileAttributes::empty();
                attrs.permissions = Some(0o755);
                client.mkdir(path, attrs).await?;
                client.close_session()?;
                Ok(())
            })
            .await
        },
    )
}

/// Rename one entry inside `directory` to `to_name`.
#[must_use]
pub fn rename_entry(
    lease: SharedSshLease,
    directory: String,
    from_name: String,
    to_name: String,
) -> Receiver<Result<(), String>> {
    spawn_sftp_task(
        &LISTING_SLOTS,
        "Too many SFTP operations are running.",
        move || async move {
            let inner = lease.clone();
            single_op(&lease, "SFTP operation timed out", move || async move {
                if !batch::validate_path(&directory)
                    || !batch::validate_name(&from_name)
                    || !batch::validate_name(&to_name)
                {
                    anyhow::bail!("Invalid name");
                }
                let client = open_client(&inner).await?;
                if directory_changed(&client, &directory).await? {
                    anyhow::bail!("The remote directory changed; refresh before retrying");
                }
                let source = batch::join(&directory, &from_name);
                let target = batch::join(&directory, &to_name);
                match client.lstat(source.clone()).await {
                    Ok(_) => {}
                    Err(error) => return Err(error.into()),
                }
                match client.lstat(target.clone()).await {
                    Ok(_) => anyhow::bail!("Destination already exists"),
                    Err(SftpError::Status(status))
                        if status.status_code == StatusCode::NoSuchFile => {}
                    Err(error) => return Err(error.into()),
                }
                client.rename(source, target).await?;
                client.close_session()?;
                Ok(())
            })
            .await
        },
    )
}

/// Run one SFTP operation with a lease check before and after.
async fn single_op<T, F, Fut>(
    lease: &SharedSshLease,
    timeout_message: &'static str,
    op: F,
) -> anyhow::Result<T>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<T>>,
{
    if !lease.is_current() {
        anyhow::bail!("SSH session disconnected or changed");
    }
    let operation = op();
    tokio::pin!(operation);
    let deadline = tokio::time::sleep(Duration::from_secs(30));
    tokio::pin!(deadline);
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    loop {
        tokio::select! {
            result = &mut operation => {
                if !lease.is_current() { anyhow::bail!("SSH session disconnected or changed"); }
                return result;
            },
            _ = tick.tick() => if !lease.is_current() { anyhow::bail!("SSH session disconnected or changed"); },
            _ = &mut deadline => anyhow::bail!(timeout_message),
        }
    }
}

/// Guards against a directory being replaced between listing and mutation.
async fn directory_changed(client: &RawSftpSession, directory: &str) -> anyhow::Result<bool> {
    let resolved = canonical_path(client, directory).await?;
    Ok(resolved != directory)
}
