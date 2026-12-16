//! Reuse authenticated SSH connections only between matching saved profiles.
//! The pool holds weak references: the last live channel owns connection teardown.
use crate::{ConnectionProfile, SshAuthPreference, ssh::SshConnection};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct PoolKey {
    profile: String,
    host: String,
    port: u16,
    user: String,
    auth: SshAuthPreference,
    identity_file: Option<String>,
    proxy: crate::ProxySpec,
    proxy_username: Option<String>,
    global_proxy_credential_id: Option<String>,
    use_global_proxy: bool,
    jumps: Vec<crate::SshJump>,
    trust: PathBuf,
}
impl PoolKey {
    pub(super) fn new(profile: &ConnectionProfile, trust: &Path) -> Self {
        Self {
            profile: profile.id.clone(),
            host: profile.host.clone(),
            port: profile.port,
            user: profile.username.clone(),
            auth: profile.ssh_auth,
            identity_file: profile.ssh_identity_file.clone(),
            proxy: profile.proxy.clone(),
            proxy_username: profile.proxy_username.clone(),
            global_proxy_credential_id: profile.global_proxy_credential_id.clone(),
            use_global_proxy: profile.use_global_proxy,
            jumps: profile.ssh_jumps.clone(),
            trust: trust.to_owned(),
        }
    }
}
struct UserLease {
    cancelled: Weak<AtomicBool>,
    owner: Weak<AtomicU64>,
    epoch: u64,
}
impl UserLease {
    fn new(cancelled: &Arc<AtomicBool>, owner: &Arc<AtomicU64>, epoch: u64) -> Self {
        Self {
            cancelled: Arc::downgrade(cancelled),
            owner: Arc::downgrade(owner),
            epoch,
        }
    }
    fn active(&self) -> bool {
        self.cancelled
            .upgrade()
            .is_some_and(|flag| !flag.load(Ordering::Acquire))
            && self
                .owner
                .upgrade()
                .is_some_and(|owner| owner.load(Ordering::Acquire) == self.epoch)
    }
}
struct Entry {
    connection: Weak<SharedConnection>,
    users: Vec<UserLease>,
}
static POOL: OnceLock<Mutex<HashMap<PoolKey, Vec<Entry>>>> = OnceLock::new();
static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();

pub(super) fn runtime() -> anyhow::Result<&'static tokio::runtime::Runtime> {
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("metroterm-ssh")
                .enable_all()
                .build()
                .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|error| anyhow::anyhow!("SSH runtime unavailable: {error}"))
}

pub(super) struct SharedConnection {
    connection: Option<SshConnection>,
    parents: Vec<SshConnection>,
}
impl SharedConnection {
    pub(super) fn new(connection: SshConnection, parents: Vec<SshConnection>) -> Arc<Self> {
        Arc::new(Self {
            connection: Some(connection),
            parents,
        })
    }
    pub(super) fn connection(&self) -> &SshConnection {
        self.connection
            .as_ref()
            .expect("live shared SSH connection")
    }
}
impl Drop for SharedConnection {
    fn drop(&mut self) {
        if let (Some(connection), Ok(runtime)) = (self.connection.take(), runtime()) {
            let parents = std::mem::take(&mut self.parents);
            runtime.spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(2), connection.disconnect()).await;
                for parent in parents.into_iter().rev() {
                    let _ = tokio::time::timeout(Duration::from_secs(2), parent.disconnect()).await;
                }
            });
        }
    }
}

/// Only a still-active owner can confer reuse. This prevents a reconnect racing
/// with the closing task from resurrecting its previous, now-unowned transport.
pub(super) fn get(
    key: &PoolKey,
    user: &Arc<AtomicBool>,
    owner: &Arc<AtomicU64>,
    epoch: u64,
) -> Option<Arc<SharedConnection>> {
    let mut pool = POOL.get_or_init(|| Mutex::new(HashMap::new())).lock();
    if user.load(Ordering::Acquire) || owner.load(Ordering::Acquire) != epoch {
        return None;
    }
    let entries = pool.get_mut(key)?;
    entries.retain(|entry| entry.connection.strong_count() > 0);
    for entry in entries {
        entry.users.retain(UserLease::active);
        if entry.users.is_empty() {
            continue;
        }
        let Some(connection) = entry.connection.upgrade() else {
            continue;
        };
        if connection.connection().is_closed() {
            continue;
        }
        entry.users.push(UserLease::new(user, owner, epoch));
        return Some(connection);
    }
    None
}

/// A separate consumer (for example SFTP or a forwarder) keeps the connection
/// alive but can open channels only while the originating tab generation is current.
#[derive(Clone)]
pub struct SharedSshLease {
    connection: Arc<SharedConnection>,
    owner: Weak<AtomicU64>,
    epoch: u64,
}
impl SharedSshLease {
    #[must_use]
    pub fn is_current(&self) -> bool {
        self.owner
            .upgrade()
            .is_some_and(|owner| owner.load(Ordering::Acquire) == self.epoch)
            && !self.connection.connection().is_closed()
    }

    pub(crate) fn remote_registry(&self) -> Arc<crate::tunnel::remote::Registry> {
        self.connection.connection().remote_registry()
    }
    pub(crate) async fn request_remote_forward(&self, port: u16) -> anyhow::Result<()> {
        if !self.is_current() {
            anyhow::bail!("SSH lease is no longer current");
        }
        self.connection
            .connection()
            .request_remote_forward(port)
            .await
    }
    pub(crate) async fn cancel_remote_forward(&self, port: u16) -> anyhow::Result<()> {
        self.connection
            .connection()
            .cancel_remote_forward(port)
            .await
    }

    /// Opens a session channel; the caller may request an SFTP subsystem on it.
    pub async fn open_session(&self) -> anyhow::Result<russh::Channel<russh::client::Msg>> {
        if !self.is_current() {
            anyhow::bail!("SSH lease is no longer current");
        }
        let channel = self.connection.connection().open_session_channel().await?;
        if !self.is_current() {
            let _ = channel.close().await;
            anyhow::bail!("SSH lease expired while opening channel");
        }
        Ok(channel)
    }

    /// Opens a direct TCP channel suitable for a local or dynamic forwarder.
    pub async fn open_direct_tcpip(
        &self,
        host: &str,
        port: u16,
    ) -> anyhow::Result<russh::Channel<russh::client::Msg>> {
        if !self.is_current() {
            anyhow::bail!("SSH lease is no longer current");
        }
        let channel = self
            .connection
            .connection()
            .open_direct_tcpip(host, port)
            .await?;
        if !self.is_current() {
            let _ = channel.close().await;
            anyhow::bail!("SSH lease expired while opening channel");
        }
        Ok(channel)
    }
}

pub(super) fn for_owner(key: &PoolKey, owner: &Arc<AtomicU64>) -> Option<SharedSshLease> {
    let mut pool = POOL.get_or_init(|| Mutex::new(HashMap::new())).lock();
    let entries = pool.get_mut(key)?;
    entries.retain(|entry| entry.connection.strong_count() > 0);
    for entry in entries {
        entry.users.retain(UserLease::active);
        let Some(user) = entry.users.iter().find(|user| {
            user.owner
                .upgrade()
                .is_some_and(|value| Arc::ptr_eq(&value, owner))
        }) else {
            continue;
        };
        let Some(connection) = entry.connection.upgrade() else {
            continue;
        };
        if connection.connection().is_closed() {
            continue;
        }
        return Some(SharedSshLease {
            connection,
            owner: Arc::downgrade(owner),
            epoch: user.epoch,
        });
    }
    None
}

pub(super) fn insert(
    key: PoolKey,
    connection: &Arc<SharedConnection>,
    user: &Arc<AtomicBool>,
    owner: &Arc<AtomicU64>,
    epoch: u64,
) {
    let mut pool = POOL.get_or_init(|| Mutex::new(HashMap::new())).lock();
    // Prune stale identities so closed connections do not accumulate indefinitely.
    pool.retain(|_, entries| {
        entries.retain(|entry| entry.connection.strong_count() > 0);
        !entries.is_empty()
    });
    pool.entry(key).or_default().push(Entry {
        connection: Arc::downgrade(connection),
        users: vec![UserLease::new(user, owner, epoch)],
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lease_is_invalidated_immediately_on_generation_change() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let owner = Arc::new(AtomicU64::new(8));
        let lease = UserLease::new(&cancelled, &owner, 8);
        assert!(lease.active());
        owner.store(9, Ordering::Release);
        assert!(!lease.active());
        owner.store(8, Ordering::Release);
        cancelled.store(true, Ordering::Release);
        assert!(!lease.active());
    }

    #[test]
    fn pool_identity_includes_profile_account_and_auth_policy() {
        let mut profile = ConnectionProfile::local_default();
        let trust = Path::new("test-store");
        let key = PoolKey::new(&profile, trust);
        profile.id.push_str("-other");
        assert_ne!(key, PoolKey::new(&profile, trust));
        let original = ConnectionProfile::local_default();
        let key = PoolKey::new(&original, trust);
        profile = original.clone();
        profile.username.push('x');
        assert_ne!(key, PoolKey::new(&profile, trust));
        profile = original.clone();
        profile.proxy = crate::ProxySpec::Socks5 {
            host: "proxy.example".into(),
            port: 1080,
        };
        assert_ne!(key, PoolKey::new(&profile, trust));
        profile = original.clone();
        profile.use_global_proxy = true;
        profile.global_proxy_credential_id = Some("0123456789abcdef0123456789abcdef".into());
        assert_ne!(key, PoolKey::new(&profile, trust));
        profile = original.clone();
        profile.ssh_identity_file = Some("~/.ssh/id_other".into());
        assert_ne!(key, PoolKey::new(&profile, trust));
        profile = original;
        profile.ssh_auth = SshAuthPreference::PrivateKey;
        assert_ne!(key, PoolKey::new(&profile, trust));
        assert_ne!(key, PoolKey::new(&profile, Path::new("other-store")));
    }
}
