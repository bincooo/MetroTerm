//! Local application privacy lock. This does not lock the operating system.
use ring::{
    pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{io, num::NonZeroU32, path::Path};

const ITERATIONS: u32 = 150_000;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PasswordHash {
    salt: [u8; 16],
    hash: [u8; 32],
    iterations: u32,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LockSettings {
    pub password: Option<PasswordHash>,
    pub skip_prompt: bool,
    /// System idle timeout in minutes; zero disables automatic locking.
    pub idle_minutes: u32,
    pub locked: bool,
}
impl LockSettings {
    pub fn has_password(&self) -> bool {
        self.password.is_some()
    }
    pub fn set_password(&mut self, password: &str) -> io::Result<()> {
        if password.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Password cannot be empty",
            ));
        }
        let mut salt = [0u8; 16];
        SystemRandom::new()
            .fill(&mut salt)
            .map_err(|_| io::Error::other("Could not obtain secure random numbers"))?;
        let mut hash = [0u8; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            NonZeroU32::new(ITERATIONS).unwrap(),
            &salt,
            password.as_bytes(),
            &mut hash,
        );
        self.password = Some(PasswordHash {
            salt,
            hash,
            iterations: ITERATIONS,
        });
        Ok(())
    }
    pub fn verify(&self, password: &str) -> bool {
        let Some(secret) = &self.password else {
            return true;
        };
        let Some(iterations) = NonZeroU32::new(secret.iterations) else {
            return false;
        };
        (50_000..=2_000_000).contains(&secret.iterations)
            && pbkdf2::verify(
                pbkdf2::PBKDF2_HMAC_SHA256,
                iterations,
                &secret.salt,
                password.as_bytes(),
                &secret.hash,
            )
            .is_ok()
    }
    pub fn load(path: &Path) -> io::Result<Self> {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let mut value: Self = serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if value
            .password
            .as_ref()
            .is_some_and(|p| !(50_000..=2_000_000).contains(&p.iterations))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid lock password parameters",
            ));
        }
        value.idle_minutes = value.idle_minutes.min(1440);
        if value.locked && !value.has_password() {
            return Ok(Self {
                locked: false,
                ..value
            });
        }
        Ok(value)
    }
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("Invalid lock configuration path"))?;
        std::fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
            let temp = parent.join(format!(".lock.{}.tmp", std::process::id()));
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&temp)?;
            f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            use std::io::Write as _;
            serde_json::to_writer_pretty(&mut f, self).map_err(io::Error::other)?;
            f.write_all(b"\n")?;
            f.sync_all()?;
            std::fs::rename(temp, path)?;
        }
        #[cfg(not(unix))]
        {
            let temp = parent.join(".lock.tmp");
            std::fs::write(
                &temp,
                serde_json::to_vec_pretty(self).map_err(io::Error::other)?,
            )?;
            std::fs::rename(temp, path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn password_is_salted_and_verified() {
        let mut a = LockSettings::default();
        let mut b = LockSettings::default();
        a.set_password("测试 123").unwrap();
        b.set_password("测试 123").unwrap();
        assert!(a.verify("测试 123"));
        assert!(!a.verify("wrong"));
        assert_ne!(
            a.password.as_ref().unwrap().salt,
            b.password.as_ref().unwrap().salt
        );
        let json = serde_json::to_string(&a).unwrap();
        assert!(!json.contains("测试 123"));
        let round: LockSettings = serde_json::from_str(&json).unwrap();
        assert!(round.verify("测试 123"));
    }
    #[test]
    fn reject_invalid_data_and_keep_unprotected_lock_transient() {
        let root = std::env::temp_dir().join(format!("metroterm-lock-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("lock.json");
        std::fs::write(&path, b"not json").unwrap();
        assert!(LockSettings::load(&path).is_err());
        LockSettings {
            locked: true,
            ..Default::default()
        }
        .save(&path)
        .unwrap();
        assert!(!LockSettings::load(&path).unwrap().locked);
        std::fs::remove_dir_all(root).unwrap();
    }
}
