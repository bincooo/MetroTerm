//! Bounded directory transfers. Traversal never intentionally follows links.
use super::*;
use russh_sftp::client::RawSftpSession;

const MAX_NODES: usize = 10_000;
const MAX_DEPTH: usize = 32;
struct LocalNode {
    path: PathBuf,
    relative: Vec<String>,
    meta: std::fs::Metadata,
}

fn local_metadata_matches(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    if a.file_type().is_symlink()
        || b.file_type().is_symlink()
        || a.is_file() != b.is_file()
        || a.is_dir() != b.is_dir()
        || a.len() != b.len()
        || a.modified().ok() != b.modified().ok()
    {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (a.dev(), a.ino()) != (b.dev(), b.ino()) {
            return false;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if a.file_attributes() & 0x400 != 0 || b.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    true
}

fn scan_local(root: &Path) -> anyhow::Result<(Vec<LocalNode>, u64)> {
    let mut stack = vec![(root.to_path_buf(), Vec::<String>::new())];
    let mut result = Vec::new();
    let mut total = 0u64;
    while let Some((path, relative)) = stack.pop() {
        if result.len() >= MAX_NODES || relative.len() > MAX_DEPTH {
            anyhow::bail!("Local tree exceeds 10000 entries or depth 32");
        }
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() || !(meta.is_file() || meta.is_dir()) {
            anyhow::bail!("Directory transfers do not support links or special files");
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                anyhow::bail!("Directory transfers do not support reparse points");
            }
        }
        if meta.is_dir() {
            for item in std::fs::read_dir(&path)? {
                let item = item?;
                let name = item
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("Local filename is not UTF-8"))?;
                if !batch::validate_name(&name) {
                    anyhow::bail!("Invalid local filename");
                }
                if stack.len() + result.len() >= MAX_NODES {
                    anyhow::bail!("Local tree exceeds 10000 entries");
                }
                let mut child = relative.clone();
                child.push(name);
                stack.push((item.path(), child));
            }
        } else {
            total = total
                .checked_add(meta.len())
                .filter(|n| *n < u64::MAX)
                .ok_or_else(|| anyhow::anyhow!("Tree size overflow"))?;
        }
        result.push(LocalNode {
            path,
            relative,
            meta,
        });
    }
    Ok((result, total))
}

fn child_path(base: &str, components: &[String]) -> anyhow::Result<String> {
    let mut path = base.to_owned();
    for component in components {
        path = batch::join(&path, component);
    }
    if path.len() > MAX_PATH_BYTES {
        anyhow::bail!("Remote path is too long");
    }
    Ok(path)
}

async fn run_child(
    lease: &SharedSshLease,
    request: &TransferRequest,
    done: &AtomicU64,
    base: u64,
) -> anyhow::Result<u64> {
    let child_done = AtomicU64::new(0);
    let child_total = AtomicU64::new(u64::MAX);
    // Boxing breaks the recursive future type: directory transfers call the
    // ordinary single-file implementation without acquiring a second slot.
    let future = Box::pin(super::transfer(lease, request, &child_done, &child_total));
    tokio::pin!(future);
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    loop {
        tokio::select! {
            result = &mut future => {
                let value = base.checked_add(child_done.load(Ordering::Relaxed)).ok_or_else(|| anyhow::anyhow!("Progress overflow"))?;
                done.store(value, Ordering::Relaxed);
                return result;
            }
            _ = tick.tick() => {
                let value = base.checked_add(child_done.load(Ordering::Relaxed)).ok_or_else(|| anyhow::anyhow!("Progress overflow"))?;
                done.store(value, Ordering::Relaxed);
            }
        }
    }
}

pub(super) async fn upload(
    client: &RawSftpSession,
    lease: &SharedSshLease,
    source: &Path,
    remote_dir: &str,
    done: &AtomicU64,
    total: &AtomicU64,
) -> anyhow::Result<u64> {
    if !batch::validate_path(remote_dir) {
        anyhow::bail!("Invalid remote directory");
    }
    let name = file_name(source)?.to_owned();
    let root = source.to_path_buf();
    let (nodes, bytes) = tokio::task::spawn_blocking(move || scan_local(&root)).await??;
    if !nodes.first().is_some_and(|n| n.meta.is_dir()) {
        anyhow::bail!("Upload source is not a directory");
    }
    total.store(bytes, Ordering::Relaxed);
    let directory = batch::verified_directory(client, remote_dir).await?;
    let target = batch::join(&directory, &name);
    // Validate all destination paths before mutating anything.
    for node in &nodes {
        child_path(&target, &node.relative)?;
    }
    let mut completed = 0u64;
    for node in nodes {
        let check_path = node.path.clone();
        let actual =
            tokio::task::spawn_blocking(move || std::fs::symlink_metadata(check_path)).await??;
        if !local_metadata_matches(&node.meta, &actual) {
            anyhow::bail!("Local tree changed during upload");
        }
        let dest = child_path(&target, &node.relative)?;
        if node.meta.is_dir() {
            let mut attrs = FileAttributes::empty();
            attrs.permissions = Some(0o700);
            client.mkdir(dest, attrs).await?;
        } else {
            let parent = dest
                .rsplit_once('/')
                .map(|(p, _)| if p.is_empty() { "/" } else { p })
                .ok_or_else(|| anyhow::anyhow!("Invalid destination"))?
                .to_owned();
            let request = TransferRequest::Upload {
                local_file: node.path,
                remote_directory: parent,
            };
            let count = run_child(lease, &request, done, completed).await?;
            if count != node.meta.len() {
                anyhow::bail!("Local file changed after tree scan");
            }
            completed = completed
                .checked_add(count)
                .ok_or_else(|| anyhow::anyhow!("Tree size overflow"))?;
        }
    }
    Ok(completed)
}

#[cfg(unix)]
fn mk_local_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let mut builder = std::fs::DirBuilder::new();
    builder.mode(0o700);
    builder.create(path)
}

#[cfg(not(unix))]
fn mk_local_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir(path)
}

pub(super) async fn download(
    client: &RawSftpSession,
    lease: &SharedSshLease,
    remote_dir: &str,
    entry: &RemoteEntry,
    local_dir: &Path,
    done: &AtomicU64,
    total: &AtomicU64,
) -> anyhow::Result<u64> {
    if !batch::validate_path(remote_dir)
        || !safe_local_component(&entry.name, cfg!(windows))
        || !entry.directory
        || entry.symlink
    {
        anyhow::bail!("Invalid remote directory entry");
    }
    let directory = batch::verified_directory(client, remote_dir).await?;
    let source = batch::join(&directory, &entry.name);
    if source.len() > MAX_PATH_BYTES {
        anyhow::bail!("Remote path is too long");
    }
    let before = client.lstat(source.clone()).await?.attrs;
    if entry.mode.is_none()
        || entry.mode != before.permissions
        || entry.size != before.size
        || entry.modified != before.mtime
        || entry.uid != before.uid
        || entry.gid != before.gid
        || !before.is_dir()
    {
        anyhow::bail!("Remote directory changed; refresh before retrying");
    }
    let nodes = super::super::tree::collect(
        client,
        &source,
        &before,
        super::super::tree::ScanMode::Transfer,
    )
    .await?;
    let mut bytes = 0u64;
    for node in &nodes {
        let suffix = node
            .path
            .strip_prefix(&source)
            .ok_or_else(|| anyhow::anyhow!("Invalid remote tree path"))?;
        for part in suffix.split('/').filter(|part| !part.is_empty()) {
            if !safe_local_component(part, cfg!(windows)) {
                anyhow::bail!("Remote filename is unsafe on this platform");
            }
        }
        if node.attrs.is_regular() {
            bytes = bytes
                .checked_add(
                    node.attrs
                        .size
                        .ok_or_else(|| anyhow::anyhow!("Remote file size missing"))?,
                )
                .filter(|n| *n < u64::MAX)
                .ok_or_else(|| anyhow::anyhow!("Tree size overflow"))?;
        }
    }
    total.store(bytes, Ordering::Relaxed);
    let base = tokio::fs::canonicalize(local_dir).await?;
    let mut completed = 0u64;
    for node in nodes {
        let now = client.lstat(node.path.clone()).await?.attrs;
        if !batch::same_metadata(&node.attrs, &now) {
            anyhow::bail!("Remote tree changed during download");
        }
        let suffix = node
            .path
            .strip_prefix(&source)
            .ok_or_else(|| anyhow::anyhow!("Invalid remote tree path"))?;
        let mut destination = base.join(&entry.name);
        for part in suffix.split('/').filter(|p| !p.is_empty()) {
            destination.push(part);
        }
        if node.attrs.is_dir() {
            tokio::task::spawn_blocking(move || mk_local_dir(&destination)).await??;
        } else {
            let remote_name = node
                .path
                .rsplit('/')
                .next()
                .ok_or_else(|| anyhow::anyhow!("Invalid remote file"))?
                .to_owned();
            let parent = node
                .path
                .rsplit_once('/')
                .map(|(p, _)| if p.is_empty() { "/" } else { p })
                .ok_or_else(|| anyhow::anyhow!("Invalid remote parent"))?
                .to_owned();
            let attrs = node.attrs;
            let remote_file = RemoteEntry {
                name: remote_name,
                directory: false,
                symlink: false,
                regular: true,
                size: attrs.size,
                mode: attrs.permissions,
                modified: attrs.mtime,
                uid: attrs.uid,
                gid: attrs.gid,
            };
            let request = TransferRequest::Download {
                remote_directory: parent,
                remote_file,
                local_directory: destination
                    .parent()
                    .ok_or_else(|| anyhow::anyhow!("Invalid local parent"))?
                    .to_path_buf(),
            };
            let count = run_child(lease, &request, done, completed).await?;
            completed = completed
                .checked_add(count)
                .ok_or_else(|| anyhow::anyhow!("Tree size overflow"))?;
        }
    }
    Ok(completed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_tree_rejects_links_and_tracks_nested_bytes() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("nested")).unwrap();
        std::fs::write(root.path().join("nested/file"), b"data").unwrap();
        let (nodes, size) = scan_local(root.path()).unwrap();
        assert_eq!(nodes.len(), 3);
        assert_eq!(size, 4);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("nested/file", root.path().join("link")).unwrap();
            assert!(scan_local(root.path()).is_err());
        }
    }
}
