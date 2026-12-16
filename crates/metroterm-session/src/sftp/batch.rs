//! Bounded, explicit remote batch actions. Not atomic; never retry automatically.
//! A timeout or lost SSH connection may occur after the server applied a request.
use super::{LISTING_SLOTS, MAX_PATH_BYTES, RemoteEntry, open_client};
use crate::SharedSshLease;
use async_channel::Receiver;
use russh_sftp::{
    client::{RawSftpSession, error::Error as SftpError},
    protocol::{FileAttributes, OpenFlags, StatusCode},
};
use std::collections::HashSet;
use std::time::Duration;

const MAX_SELECTED: usize = 250;

#[derive(Clone, Debug)]
pub enum RemoteBatchAction {
    Delete,
    Copy { destination: String },
    Move { destination: String },
    Permissions { mode: u32 },
}

#[derive(Debug)]
pub struct BatchOutcome {
    pub completed: usize,
    pub failures: Vec<String>,
}

/// Requests are limited and fail closed. No operation is automatically retried.
/// A disconnect or timeout is ambiguous: the last server operation may have completed.
#[must_use]
pub fn execute(
    lease: SharedSshLease,
    directory: String,
    items: Vec<RemoteEntry>,
    action: RemoteBatchAction,
) -> Receiver<Result<BatchOutcome, String>> {
    super::spawn_sftp_task(
        &LISTING_SLOTS,
        "Too many SFTP operations are running.",
        move || async move { run_with_deadline(&lease, &directory, &items, &action).await },
    )
}

pub(super) fn validate_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name.len() <= MAX_PATH_BYTES
        && !name.contains('/')
        && !name.chars().any(char::is_control)
}
pub(super) fn join(dir: &str, name: &str) -> String {
    format!("{}/{}", dir.trim_end_matches('/'), name)
}
pub(super) fn validate_path(path: &str) -> bool {
    path.starts_with('/') && path.len() <= MAX_PATH_BYTES && !path.chars().any(char::is_control)
}

async fn run_with_deadline(
    lease: &SharedSshLease,
    directory: &str,
    items: &[RemoteEntry],
    action: &RemoteBatchAction,
) -> anyhow::Result<BatchOutcome> {
    if !validate_path(directory) || items.is_empty() || items.len() > MAX_SELECTED {
        anyhow::bail!("Invalid remote directory or selection");
    }
    let mut distinct = HashSet::new();
    if items
        .iter()
        .any(|item| !validate_name(&item.name) || !distinct.insert(&item.name))
    {
        anyhow::bail!("Invalid or duplicated remote filename");
    }
    if matches!(action, RemoteBatchAction::Permissions { mode } if *mode > 0o777) {
        anyhow::bail!("Invalid permission mode");
    }
    let op = run_inner(lease, directory, items, action);
    tokio::pin!(op);
    let timeout = tokio::time::sleep(Duration::from_secs(120));
    tokio::pin!(timeout);
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    loop {
        tokio::select! {
            result = &mut op => return result,
            _ = tick.tick() => if !lease.is_current() { anyhow::bail!("SSH session changed; the last remote operation may have completed. Inspect files before retrying."); },
            _ = &mut timeout => anyhow::bail!("SFTP operation timed out; the last remote operation may have completed. Inspect files before retrying."),
        }
    }
}

pub(super) async fn canonical(client: &RawSftpSession, path: &str) -> anyhow::Result<String> {
    let value = super::utf8_path(
        client
            .realpath(path)
            .await?
            .files
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("SFTP server returned no canonical path"))?
            .filename,
    )?;
    if !validate_path(&value) {
        anyhow::bail!("SFTP server returned an invalid path");
    }
    Ok(value)
}

/// Resolve `directory` and reject it if the server canonicalizes it elsewhere.
pub(super) async fn verified_directory(
    client: &RawSftpSession,
    directory: &str,
) -> anyhow::Result<String> {
    let resolved = canonical(client, directory).await?;
    if resolved != directory {
        anyhow::bail!("Remote directory changed; refresh before retrying");
    }
    Ok(resolved)
}

async fn run_inner(
    lease: &SharedSshLease,
    directory: &str,
    items: &[RemoteEntry],
    action: &RemoteBatchAction,
) -> anyhow::Result<BatchOutcome> {
    let client = open_client(lease).await?;
    if canonical(&client, directory).await? != directory {
        anyhow::bail!("The remote directory changed; refresh before retrying");
    }
    let destination = match action {
        RemoteBatchAction::Copy { destination } | RemoteBatchAction::Move { destination } => {
            if destination.len() > MAX_PATH_BYTES
                || destination.chars().any(char::is_control)
                || destination.is_empty()
            {
                anyhow::bail!("Invalid destination path");
            }
            let path = if destination.starts_with('/') {
                destination.clone()
            } else {
                join(directory, destination)
            };
            let resolved = canonical(&client, &path).await?;
            if !client.stat(resolved.clone()).await?.attrs.is_dir() {
                anyhow::bail!("Destination is not a directory");
            }
            Some(resolved)
        }
        _ => None,
    };
    let mut planned = Vec::with_capacity(items.len());
    let mut scanned_nodes = 0usize;
    // Preflight all selected names before doing any mutation.
    for item in items {
        let name = &item.name;
        let source = join(directory, name);
        if source.len() > MAX_PATH_BYTES {
            anyhow::bail!("Remote path is too long");
        }
        let attrs = client.lstat(source.clone()).await?.attrs;
        if item.mode.is_none()
            || item.mode != attrs.permissions
            || item.size != attrs.size
            || item.modified != attrs.mtime
            || item.uid != attrs.uid
            || item.gid != attrs.gid
        {
            anyhow::bail!("{name}: remote metadata changed; refresh before retrying");
        }
        if matches!(action, RemoteBatchAction::Permissions { .. })
            && !(attrs.is_regular() || attrs.is_dir())
        {
            anyhow::bail!("{name}: permission changes do not support links or special files");
        }
        let target = if let Some(dest) = &destination {
            let target = join(dest, name);
            if target.len() > MAX_PATH_BYTES {
                anyhow::bail!("Remote destination path is too long");
            }
            match client.lstat(target.clone()).await {
                Ok(_) => anyhow::bail!("{name}: destination already exists"),
                Err(SftpError::Status(status)) if status.status_code == StatusCode::NoSuchFile => {}
                Err(e) => return Err(e.into()),
            }
            if attrs.is_dir() {
                let source_real = canonical(&client, &source).await?;
                if dest == &source_real || dest.starts_with(&(source_real + "/")) {
                    anyhow::bail!("Cannot move a directory into itself");
                }
            }
            Some(target)
        } else {
            None
        };
        let tree = if matches!(
            action,
            RemoteBatchAction::Copy { .. } | RemoteBatchAction::Delete
        ) {
            Some(
                super::tree::collect(
                    &client,
                    &source,
                    &attrs,
                    if matches!(action, RemoteBatchAction::Copy { .. }) {
                        super::tree::ScanMode::Copy
                    } else {
                        super::tree::ScanMode::Delete
                    },
                )
                .await?,
            )
        } else {
            None
        };
        if let Some(nodes) = tree.as_ref() {
            scanned_nodes = scanned_nodes.saturating_add(nodes.len());
            if scanned_nodes > super::tree::MAX_TREE_NODES {
                anyhow::bail!("Selected remote trees exceed 10000 entries in total");
            }
        }
        planned.push((name, source, target, attrs, tree));
    }
    let link_order = if planned.iter().any(|(_, _, _, _, tree)| {
        tree.as_ref()
            .is_some_and(|nodes| nodes.iter().any(|node| node.link_target.is_some()))
    }) {
        Some(super::links::probe(&client, destination.as_deref().expect("copy destination")).await?)
    } else {
        None
    };
    let mut outcome = BatchOutcome {
        completed: 0,
        failures: Vec::new(),
    };
    for (name, source, target, attrs, tree) in planned {
        if !lease.is_current() {
            anyhow::bail!(
                "SSH session changed; earlier operations may have completed. Inspect files before retrying."
            );
        }
        let result: anyhow::Result<()> = match action {
            RemoteBatchAction::Delete => {
                delete_tree(&client, tree.expect("preflight tree"), lease).await
            }
            RemoteBatchAction::Move { .. } => match client.lstat(source.clone()).await {
                Ok(now) if same_metadata(&attrs, &now.attrs) => client
                    .rename(source, target.expect("preflight target"))
                    .await
                    .map(|_| ())
                    .map_err(Into::into),
                Ok(_) => Err(anyhow::anyhow!("source changed before move")),
                Err(e) => Err(e.into()),
            },
            RemoteBatchAction::Copy { .. } => {
                copy_tree(
                    &client,
                    &source,
                    &target.expect("preflight target"),
                    tree.expect("preflight tree"),
                    lease,
                    link_order,
                )
                .await
            }
            RemoteBatchAction::Permissions { mode } => {
                set_file_mode(&client, &source, &attrs, *mode).await
            }
        };
        match result {
            Ok(()) => outcome.completed += 1,
            Err(e) => outcome.failures.push(format!("{name}: {e}")),
        }
    }
    client.close_session()?;
    Ok(outcome)
}

async fn delete_tree(
    client: &RawSftpSession,
    nodes: Vec<super::tree::Node>,
    lease: &SharedSshLease,
) -> anyhow::Result<()> {
    for node in nodes.into_iter().rev() {
        if !lease.is_current() {
            anyhow::bail!("SSH session changed; tree deletion may be partial");
        }
        let now = client.lstat(node.path.clone()).await?.attrs;
        // Directory timestamps change as we remove their children.
        let unchanged = if node.attrs.is_dir() {
            node.attrs.permissions == now.permissions
                && node.attrs.uid == now.uid
                && node.attrs.gid == now.gid
                && now.is_dir()
        } else {
            same_metadata(&node.attrs, &now)
        };
        if !unchanged {
            anyhow::bail!("Remote entry changed; tree deletion may be partial");
        }
        if now.is_dir() {
            client.rmdir(node.path).await?;
        } else {
            client.remove(node.path).await?;
        }
    }
    Ok(())
}

async fn copy_tree(
    client: &RawSftpSession,
    root: &str,
    target: &str,
    nodes: Vec<super::tree::Node>,
    lease: &SharedSshLease,
    link_order: Option<super::links::LinkOrder>,
) -> anyhow::Result<()> {
    let mut dirs = Vec::new();
    for node in nodes {
        if !lease.is_current() {
            anyhow::bail!("SSH session changed; tree copy may be partial");
        }
        let now = client.lstat(node.path.clone()).await?.attrs;
        if !same_metadata(&node.attrs, &now) {
            anyhow::bail!("Remote entry changed; tree copy may be partial");
        }
        let suffix = node
            .path
            .strip_prefix(root)
            .ok_or_else(|| anyhow::anyhow!("Invalid tree path"))?;
        let destination = format!("{target}{suffix}");
        if destination.len() > MAX_PATH_BYTES {
            anyhow::bail!("Remote destination path too long");
        }
        if node.attrs.is_dir() {
            let mut initial = FileAttributes::empty();
            initial.permissions = Some(0o700);
            client.mkdir(destination.clone(), initial).await?;
            dirs.push((destination, node.attrs.permissions.unwrap_or(0o700) & 0o777));
        } else if let Some(target) = &node.link_target {
            if super::links::read_target(client, &node.path).await? != *target {
                anyhow::bail!("Remote symbolic link changed; tree copy may be partial");
            }
            super::links::create(
                client,
                link_order.expect("preflight link order"),
                &destination,
                target,
            )
            .await?;
        } else {
            copy_file(client, &node.path, &destination, &node.attrs).await?;
        }
    }
    for (dir, mode) in dirs.into_iter().rev() {
        let mut attrs = FileAttributes::empty();
        attrs.permissions = Some(mode);
        client.setstat(dir, attrs).await?;
    }
    Ok(())
}

pub(super) fn same_metadata(a: &FileAttributes, b: &FileAttributes) -> bool {
    a.permissions == b.permissions
        && a.size == b.size
        && a.mtime == b.mtime
        && a.uid == b.uid
        && a.gid == b.gid
}

fn same_attrs(a: &FileAttributes, b: &FileAttributes) -> bool {
    same_metadata(a, b) && b.is_regular()
}
pub(super) async fn open_checked(
    client: &RawSftpSession,
    path: &str,
    before: &FileAttributes,
) -> anyhow::Result<russh_sftp::protocol::SftpHandle> {
    let handle = if before.is_dir() {
        client.opendir(path).await?.handle
    } else {
        client
            .open(path, OpenFlags::READ, FileAttributes::empty())
            .await?
            .handle
    };
    let opened = client.fstat(handle.clone()).await?.attrs;
    let now = client.lstat(path).await?.attrs;
    if !same_metadata(before, &opened) || !same_metadata(before, &now) {
        anyhow::bail!("remote file changed since listing");
    }
    Ok(handle)
}
async fn set_file_mode(
    client: &RawSftpSession,
    source: &str,
    before: &FileAttributes,
    mode: u32,
) -> anyhow::Result<()> {
    let mut attrs = FileAttributes::empty();
    attrs.permissions = Some(mode);
    if before.is_regular() {
        match open_checked(client, source, before).await {
            Ok(handle) => {
                client.fsetstat(handle.clone(), attrs).await?;
                client.close(handle).await?;
                return Ok(());
            }
            Err(error) if matches!(error.downcast_ref::<SftpError>(), Some(SftpError::Status(status)) if status.status_code == StatusCode::PermissionDenied) =>
            {
                // The owner may chmod an unreadable file even though opening it for
                // FSETSTAT is forbidden. Use guarded path SETSTAT as for directories.
            }
            Err(error) => return Err(error),
        }
    }
    let now = client.lstat(source).await?.attrs;
    if !same_metadata(before, &now) || !(now.is_dir() || now.is_regular()) {
        anyhow::bail!("remote entry changed since listing");
    }
    // SFTP v3 lacks portable O_PATH or directory-handle fsetstat. SETSTAT follows
    // links; an adversarial concurrent replacement can redirect this operation.
    client.setstat(source, attrs).await?;
    Ok(())
}
async fn copy_file(
    client: &RawSftpSession,
    source: &str,
    target: &str,
    before: &FileAttributes,
) -> anyhow::Result<()> {
    let source = open_checked(client, source, before).await?;
    let mut initial = FileAttributes::empty();
    initial.permissions = Some(before.permissions.unwrap_or(0o600) & 0o777);
    let dest = client
        .open(
            target,
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
            initial,
        )
        .await?
        .handle;
    let mut offset = 0u64;
    loop {
        match client.read(source.clone(), offset, 32768).await {
            Ok(data) => {
                if data.data.is_empty() {
                    anyhow::bail!(
                        "server returned an empty data packet; destination may be incomplete"
                    );
                }
                offset = offset
                    .checked_add(data.data.len() as u64)
                    .ok_or_else(|| anyhow::anyhow!("file size overflow"))?;
                if before.size.is_none_or(|size| offset > size) {
                    anyhow::bail!("file grew during copy; destination may be incomplete");
                }
                client
                    .write(dest.clone(), offset - data.data.len() as u64, data.data)
                    .await?;
            }
            Err(SftpError::Status(status)) if status.status_code == StatusCode::Eof => break,
            Err(error) => return Err(error.into()),
        }
    }
    let after = client.fstat(source.clone()).await?.attrs;
    if !same_attrs(before, &after) || before.size != Some(offset) {
        anyhow::bail!("source changed while copying; destination may be incomplete");
    }
    client.close(dest).await?;
    client.close(source).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_traversal_controls_and_overlong_names() {
        for name in ["", ".", "..", "bad/name", "bad\nname"] {
            assert!(!validate_name(name));
        }
        assert!(validate_name("hello 世界.txt"));
        assert!(!validate_path("relative"));
    }
}
