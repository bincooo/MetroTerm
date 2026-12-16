//! Explicitly requested, OS-managed password storage. There is no plaintext fallback.
//! Slots include the *verified* server key, endpoint and username so a password
//! cannot silently migrate to another host identity or account.
use zeroize::Zeroizing;

#[derive(Clone)]
pub(crate) struct PasswordSlot {
    account: String,
    service: &'static str,
}

impl PasswordSlot {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    pub(crate) fn new(host: &str, port: u16, username: &str, fingerprint: &str) -> Self {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(b"MetroTerm SSH password slot v1\0");
        for part in [
            host.as_bytes(),
            &port.to_be_bytes(),
            username.as_bytes(),
            fingerprint.as_bytes(),
        ] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part);
        }
        let account = crate::hex_encode(&hash.finalize());
        Self {
            account,
            service: "org.metroterm.gpui.ssh.password.v1",
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    pub(crate) fn new(_: &str, _: u16, _: &str, _: &str) -> Self {
        Self {
            account: String::new(),
            service: "org.metroterm.gpui.ssh.password.v1",
        }
    }

    /// A fresh, unguessable identifier makes asynchronous saves transactional:
    /// stale/cancelled writes never replace a credential used by live settings.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    pub(crate) fn proxy(
        scope: crate::proxy::ProxyScope,
        spec: &crate::ProxySpec,
        username: &str,
        id: &str,
    ) -> Result<Self, ()> {
        use sha2::{Digest, Sha256};
        if id.len() != 32 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(());
        }
        let (kind, host, port) = match spec {
            crate::ProxySpec::Socks5 { host, port } => ("socks5", host.as_str(), *port),
            crate::ProxySpec::HttpConnect { host, port } => ("http-connect", host.as_str(), *port),
            crate::ProxySpec::None => return Err(()),
        };
        let scope = match scope {
            crate::proxy::ProxyScope::Global => "global",
            crate::proxy::ProxyScope::Session => "session",
        };
        let mut hash = Sha256::new();
        hash.update(b"MetroTerm proxy credential v2\0");
        for part in [
            scope.as_bytes(),
            kind.as_bytes(),
            host.as_bytes(),
            &port.to_be_bytes(),
            username.as_bytes(),
            id.as_bytes(),
        ] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part);
        }
        let account = crate::hex_encode(&hash.finalize());
        Ok(Self {
            account,
            service: "org.metroterm.gpui.proxy.password.v2",
        })
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    pub(crate) fn proxy(
        _: crate::proxy::ProxyScope,
        _: &crate::ProxySpec,
        _: &str,
        _: &str,
    ) -> Result<Self, ()> {
        Err(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn entry(&self) -> Result<keyring::Entry, ()> {
        keyring::Entry::new(self.service, &self.account).map_err(|_| ())
    }

    pub(crate) fn read(&self) -> Result<Option<Zeroizing<String>>, ()> {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        {
            match self.entry()?.get_password() {
                Ok(value) if value.len() <= 4096 => Ok(Some(Zeroizing::new(value))),
                Ok(value) => {
                    drop(Zeroizing::new(value));
                    Err(())
                }
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(keyring::Error::BadEncoding(mut bytes)) => {
                    use zeroize::Zeroize;
                    bytes.zeroize();
                    Err(())
                }
                Err(_) => Err(()),
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            Err(())
        }
    }

    pub(crate) fn save(&self, secret: &str) -> Result<(), ()> {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        {
            self.entry()?.set_password(secret).map_err(|_| ())
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            let _ = secret;
            Err(())
        }
    }

    pub(crate) fn delete(&self) -> Result<(), ()> {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        {
            match self.entry()?.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(_) => Err(()),
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            Err(())
        }
    }
}

/// Native keyring calls are blocking and can wait for an unlock prompt. Run at
/// most one detached call at a time; an unavailable/stuck service must not
/// stall the SSH reactor, and requests from stale connection generations fail.
pub(crate) enum Action {
    Read,
    Save(Zeroizing<String>),
    Delete,
}
pub(crate) enum Outcome {
    Read(Option<Zeroizing<String>>),
    Done,
}
pub(crate) static KEYRING_CALL: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) async fn call(
    slot: PasswordSlot,
    action: Action,
    owner: std::sync::Arc<std::sync::atomic::AtomicU64>,
    epoch: u64,
) -> Result<Outcome, ()> {
    use std::sync::atomic::Ordering;
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("metroterm-keyring".into())
        .spawn(move || {
            let result = (|| {
                let _guard = KEYRING_CALL.try_lock().map_err(|_| ())?;
                if owner.load(Ordering::Acquire) != epoch {
                    return Err(());
                }
                match action {
                    Action::Read => slot.read().map(Outcome::Read),
                    Action::Save(secret) => slot.save(&secret).map(|()| Outcome::Done),
                    Action::Delete => slot.delete().map(|()| Outcome::Done),
                }
            })();
            let _ = tx.send(result);
        })
        .map_err(|_| ())?;
    tokio::time::timeout(std::time::Duration::from_secs(15), rx)
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn password_slots_separate_identity_account_and_port() {
        let slot = |host, port, username, fp| PasswordSlot::new(host, port, username, fp).account;
        let a = slot("host", 22, "alice", "SHA256:a");
        for other in [
            slot("host", 23, "alice", "SHA256:a"),
            slot("host", 22, "bob", "SHA256:a"),
            slot("other", 22, "alice", "SHA256:a"),
            slot("host", 22, "alice", "SHA256:b"),
        ] {
            assert_ne!(a, other);
        }
        assert_ne!(slot("a", 22, "bc", "x"), slot("ab", 22, "c", "x"));
    }
    #[test]
    fn proxy_slots_bind_protocol_endpoint_user_and_random_id() {
        let http = crate::ProxySpec::HttpConnect {
            host: "proxy.example".into(),
            port: 8080,
        };
        let id = "0123456789abcdef0123456789abcdef";
        let slot =
            PasswordSlot::proxy(crate::proxy::ProxyScope::Global, &http, "alice", id).unwrap();
        assert_ne!(
            slot.service,
            PasswordSlot::new("proxy.example", 8080, "alice", "key").service
        );
        for other in [
            PasswordSlot::proxy(crate::proxy::ProxyScope::Global, &http, "bob", id).unwrap(),
            PasswordSlot::proxy(
                crate::proxy::ProxyScope::Global,
                &crate::ProxySpec::Socks5 {
                    host: "proxy.example".into(),
                    port: 8080,
                },
                "alice",
                id,
            )
            .unwrap(),
            PasswordSlot::proxy(
                crate::proxy::ProxyScope::Global,
                &crate::ProxySpec::HttpConnect {
                    host: "other".into(),
                    port: 8080,
                },
                "alice",
                id,
            )
            .unwrap(),
            PasswordSlot::proxy(
                crate::proxy::ProxyScope::Global,
                &crate::ProxySpec::HttpConnect {
                    host: "proxy.example".into(),
                    port: 8081,
                },
                "alice",
                id,
            )
            .unwrap(),
            PasswordSlot::proxy(
                crate::proxy::ProxyScope::Global,
                &http,
                "alice",
                "1123456789abcdef0123456789abcdef",
            )
            .unwrap(),
            // Same endpoint and user but a different scope must not collide.
            PasswordSlot::proxy(crate::proxy::ProxyScope::Session, &http, "alice", id).unwrap(),
        ] {
            assert_ne!(slot.account, other.account);
        }
        assert!(
            PasswordSlot::proxy(crate::proxy::ProxyScope::Global, &http, "alice", "invalid")
                .is_err()
        );
    }

    #[test]
    #[ignore = "requires isolated unlocked Secret Service"]
    fn global_proxy_store_roundtrip_and_binding() {
        let spec = crate::ProxySpec::Socks5 {
            host: "proxy.fixture".into(),
            port: 1080,
        };
        let id = crate::proxy::save_global_password(
            &spec,
            "alice",
            Zeroizing::new("fixture-secret-never-real".into()),
        )
        .unwrap();
        assert_eq!(
            crate::proxy::read_global_password(&spec, "alice", &id)
                .unwrap()
                .as_str(),
            "fixture-secret-never-real"
        );
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "credential_store::tests::global_proxy_child_reads_persistent_slot",
            ])
            .env("METROTERM_FIXTURE_CREDENTIAL_ID", &id)
            .status()
            .unwrap();
        assert!(
            status.success(),
            "fresh process could not read system credential"
        );
        assert!(crate::proxy::read_global_password(&spec, "bob", &id).is_err());
        assert!(
            crate::proxy::read_global_password(
                &crate::ProxySpec::HttpConnect {
                    host: "proxy.fixture".into(),
                    port: 1080
                },
                "alice",
                &id
            )
            .is_err()
        );
        let other =
            crate::proxy::save_global_password(&spec, "alice", Zeroizing::new("different".into()))
                .unwrap();
        assert_ne!(id, other);
        assert_eq!(
            crate::proxy::read_global_password(&spec, "alice", &id)
                .unwrap()
                .as_str(),
            "fixture-secret-never-real"
        );
        crate::proxy::delete_global_password(&spec, "alice", &id).unwrap();
        crate::proxy::delete_global_password(&spec, "alice", &other).unwrap();
    }

    #[test]
    #[ignore = "spawned only by global proxy credential round-trip"]
    fn global_proxy_child_reads_persistent_slot() {
        let id = std::env::var("METROTERM_FIXTURE_CREDENTIAL_ID").unwrap();
        let spec = crate::ProxySpec::Socks5 {
            host: "proxy.fixture".into(),
            port: 1080,
        };
        assert_eq!(
            crate::proxy::read_global_password(&spec, "alice", &id)
                .unwrap()
                .as_str(),
            "fixture-secret-never-real"
        );
    }

    #[test]
    #[ignore = "requires isolated unlocked Secret Service"]
    fn system_store_roundtrip() {
        let slot = PasswordSlot::new("fixture.local", 2222, "test", "SHA256:fixture");
        slot.delete().unwrap();
        assert!(slot.read().unwrap().is_none());
        slot.save("fixture-secret-never-real").unwrap();
        assert_eq!(
            slot.read().unwrap().unwrap().as_str(),
            "fixture-secret-never-real"
        );
        let different = PasswordSlot::new("fixture.local", 2222, "test", "SHA256:changed");
        assert!(different.read().unwrap().is_none());
        slot.delete().unwrap();
        assert!(slot.read().unwrap().is_none());
    }
}
