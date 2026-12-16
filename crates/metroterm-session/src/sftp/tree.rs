//! Bounded SFTP tree traversal. Symlinks are never followed intentionally.
use super::{
    MAX_PATH_BYTES,
    batch::{join, validate_name},
};
use russh_sftp::{
    client::{RawSftpSession, error::Error as SftpError},
    protocol::{FileAttributes, StatusCode},
};

pub(super) struct Node {
    pub path: String,
    pub attrs: FileAttributes,
    pub link_target: Option<String>,
}
#[derive(Clone, Copy)]
pub(super) enum ScanMode {
    Delete,
    Copy,
    Transfer,
}
pub(super) const MAX_TREE_NODES: usize = 10_000;
const MAX_DEPTH: usize = 32;

pub(super) async fn collect(
    client: &RawSftpSession,
    root: &str,
    root_attrs: &FileAttributes,
    mode: ScanMode,
) -> anyhow::Result<Vec<Node>> {
    let mut stack = vec![(root.to_owned(), root_attrs.clone(), 0usize)];
    let mut nodes = Vec::new();
    while let Some((path, attrs, depth)) = stack.pop() {
        if nodes.len() >= MAX_TREE_NODES || depth > MAX_DEPTH {
            anyhow::bail!("Remote tree exceeds 10000 entries or depth 32");
        }
        if attrs.permissions.is_none() {
            anyhow::bail!("Remote server did not return file type");
        }
        let mut link_target = None;
        if !matches!(mode, ScanMode::Delete) {
            if attrs.is_regular() {
                if attrs.size.is_none() {
                    anyhow::bail!("Remote server omitted file size");
                }
            } else if attrs.is_symlink() && matches!(mode, ScanMode::Copy) {
                link_target = Some(super::links::read_target(client, &path).await?);
                let current = client.lstat(path.clone()).await?.attrs;
                if !super::batch::same_metadata(&attrs, &current) {
                    anyhow::bail!("Remote symbolic link changed during scan");
                }
            } else if !attrs.is_dir() {
                anyhow::bail!(
                    "Remote directory copies support only directories and regular files, not links or special files"
                );
            }
        }
        if attrs.is_dir() {
            let current = client.lstat(path.clone()).await?.attrs;
            if !super::batch::same_metadata(&attrs, &current) {
                anyhow::bail!("Remote directory changed during scan");
            }
            let handle = client.opendir(path.clone()).await?.handle;
            let mut seen = std::collections::HashSet::new();
            loop {
                match client.readdir(handle.clone()).await {
                    Ok(batch) => {
                        for entry in batch.files {
                            let name = super::utf8_path(entry.filename)?;
                            if name == "." || name == ".." {
                                continue;
                            }
                            if !validate_name(&name) || !seen.insert(name.clone()) {
                                anyhow::bail!("Invalid or duplicate filename in remote directory");
                            }
                            let child = join(&path, &name);
                            if child.len() > MAX_PATH_BYTES
                                || stack.len() + nodes.len() >= MAX_TREE_NODES
                            {
                                anyhow::bail!("Remote tree exceeds limits");
                            }
                            stack.push((child, entry.attrs, depth + 1));
                        }
                    }
                    Err(SftpError::Status(status)) if status.status_code == StatusCode::Eof => {
                        break;
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            client.close(handle).await?;
        }
        nodes.push(Node {
            path,
            attrs,
            link_target,
        });
    }
    Ok(nodes)
}
