//! Safely identify SFTP v3 symlink argument order in an isolated directory.
use super::{MAX_PATH_BYTES, batch::join};
use russh_sftp::{
    client::{RawSftpSession, error::Error as SftpError},
    protocol::{FileAttributes, StatusCode},
};

#[derive(Clone, Copy)]
pub(super) enum LinkOrder {
    Standard,
    OpenSsh,
}

pub(super) async fn read_target(client: &RawSftpSession, path: &str) -> anyhow::Result<String> {
    let mut files = client.readlink(path).await?.files;
    if files.len() != 1 {
        anyhow::bail!("Server returned an invalid symbolic link target");
    }
    let target = super::utf8_path(files.pop().expect("one result").filename)?;
    if target.is_empty() || target.len() > MAX_PATH_BYTES || target.contains('\0') {
        anyhow::bail!("Symbolic link target cannot be represented safely");
    }
    Ok(target)
}

pub(super) async fn create(
    client: &RawSftpSession,
    order: LinkOrder,
    link: &str,
    target: &str,
) -> anyhow::Result<()> {
    match order {
        LinkOrder::Standard => client.symlink(link, target).await?,
        LinkOrder::OpenSsh => client.symlink(target, link).await?,
    };
    Ok(())
}

async fn missing(client: &RawSftpSession, path: &str) -> anyhow::Result<bool> {
    match client.lstat(path).await {
        Ok(_) => Ok(false),
        Err(SftpError::Status(s)) if s.status_code == StatusCode::NoSuchFile => Ok(true),
        Err(e) => Err(e.into()),
    }
}

/// The two potential link names are both inside a fresh, randomly named
/// directory. Neither dialect can create a probe at the user's link target.
/// On an ambiguous response we fail closed and may leave the probe directory.
pub(super) async fn probe(client: &RawSftpSession, destination: &str) -> anyhow::Result<LinkOrder> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|e| anyhow::anyhow!("Random generator failed: {e}"))?;
    let suffix = crate::hex_encode(&random);
    let dir = join(destination, &format!(".metroterm-link-probe-{suffix}"));
    let first = join(&dir, "first");
    let second = join(&dir, "second");
    if second.len() > MAX_PATH_BYTES {
        anyhow::bail!("Probe path too long");
    }
    run_probe(client, &dir, &first, &second)
        .await
        .map_err(|error| anyhow::anyhow!("{error}; inspect possible probe directory: {dir}"))
}

async fn run_probe(
    client: &RawSftpSession,
    dir: &str,
    first: &str,
    second: &str,
) -> anyhow::Result<LinkOrder> {
    let mut attrs = FileAttributes::empty();
    attrs.permissions = Some(0o700);
    client.mkdir(dir, attrs).await?;
    // Failures may be ambiguous and can leave this isolated directory behind.
    client.symlink(first, second).await?;
    let order = if !missing(client, first).await?
        && missing(client, second).await?
        && client.lstat(first).await?.attrs.is_symlink()
        && read_target(client, first).await? == second
    {
        client.remove(first).await?;
        LinkOrder::Standard
    } else if missing(client, first).await?
        && !missing(client, second).await?
        && client.lstat(second).await?.attrs.is_symlink()
        && read_target(client, second).await? == first
    {
        client.remove(second).await?;
        LinkOrder::OpenSsh
    } else {
        anyhow::bail!(
            "Cannot safely identify SFTP symbolic link semantics; probe directory may remain: {dir}"
        );
    };
    client.rmdir(dir).await?;
    Ok(order)
}
