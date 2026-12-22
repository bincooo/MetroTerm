//! Windows host pins are per-user local-machine Generic Credentials, not files.
//! A named cross-session mutex serializes verify/accept for cooperating clients.
use super::{PublicKey, Verification, identity, normalize_host, verify_entries};
use sha2::{Digest, Sha256};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_NOT_FOUND, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Credentials::{
    CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW,
    CredFree, CredReadW, CredWriteW,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

// Length-prefix each field: no endpoint or directory can alias another by concatenation.
fn slot(directory: &Path, host: &str, port: u16) -> String {
    let mut hash = Sha256::new();
    hash.update(b"MetroTerm Windows SSH host pin v1\0");
    let dir: Vec<u8> = directory
        .as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect();
    for field in [dir.as_slice(), host.as_bytes(), &port.to_be_bytes()] {
        hash.update((field.len() as u64).to_be_bytes());
        hash.update(field);
    }
    crate::hex_encode(&hash.finalize())
}

struct MutexGuard(HANDLE);
impl MutexGuard {
    fn acquire(slot: &str) -> io::Result<Self> {
        let name = wide(&format!(r"Global\MetroTerm.SshHostPin.v1.{slot}"));
        // SAFETY: name is NUL terminated and lives through the call. The default
        // descriptor is derived from the current token; no handle is inherited.
        let handle = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: handle is a valid mutex handle owned by this guard after success.
        match unsafe { WaitForSingleObject(handle, 15_000) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(handle)),
            error => {
                let result = if error == WAIT_TIMEOUT {
                    io::Error::new(io::ErrorKind::TimedOut, "SSH host pin lock timed out")
                } else {
                    io::Error::last_os_error()
                };
                // SAFETY: acquisition failed; this live handle is closed exactly once.
                unsafe { CloseHandle(handle) };
                Err(result)
            }
        }
    }
}
impl Drop for MutexGuard {
    fn drop(&mut self) {
        // SAFETY: guard is created and dropped on its owning blocking thread.
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

struct Credential(*mut CREDENTIALW);
impl Drop for Credential {
    fn drop(&mut self) {
        // SAFETY: pointer is returned by CredReadW and freed once.
        unsafe { CredFree(self.0.cast()) };
    }
}

fn read_pin(name: &[u16]) -> io::Result<Option<PublicKey>> {
    let mut raw = ptr::null_mut();
    // SAFETY: the name is NUL terminated and raw is a valid output pointer.
    if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) } == 0 {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
            Ok(None)
        } else {
            Err(error)
        };
    }
    if raw.is_null() {
        return Err(io::Error::other("Invalid Windows SSH pin response"));
    }
    let credential = Credential(raw);
    // SAFETY: successful CredReadW returns a valid CREDENTIALW owned by credential.
    let data = unsafe { &*credential.0 };
    let len = data.CredentialBlobSize as usize;
    if len == 0 || len > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize || data.CredentialBlob.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid Windows SSH pin",
        ));
    }
    // SAFETY: Windows supplies a buffer of CredentialBlobSize bytes until CredFree.
    let bytes = unsafe { std::slice::from_raw_parts(data.CredentialBlob, len) };
    let text = std::str::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid Windows SSH pin"))?;
    let key = PublicKey::from_openssh(text)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid Windows SSH pin"))?;
    Ok(Some(key))
}

fn write_pin(name: &mut [u16], key: &PublicKey) -> io::Result<()> {
    let mut encoded = key
        .to_openssh()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Cannot encode SSH host key"))?
        .into_bytes();
    if encoded.is_empty() || encoded.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "SSH host key exceeds Windows credential limit",
        ));
    }
    let mut user = wide("MetroTerm SSH host pin");
    // SAFETY: all fields begin zeroed; Windows documents zero for unused fields.
    let mut credential: CREDENTIALW = unsafe { std::mem::zeroed() };
    credential.Type = CRED_TYPE_GENERIC;
    credential.TargetName = name.as_mut_ptr();
    credential.CredentialBlobSize = encoded.len() as u32;
    credential.CredentialBlob = encoded.as_mut_ptr();
    credential.Persist = CRED_PERSIST_LOCAL_MACHINE;
    credential.UserName = user.as_mut_ptr();
    // SAFETY: all pointers in credential remain valid for the synchronous call.
    if unsafe { CredWriteW(&credential, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn verify(
    directory: &Path,
    host: &str,
    port: u16,
    key: &PublicKey,
    accept: bool,
) -> io::Result<Verification> {
    let host = normalize_host(host, port)?;
    let id = slot(directory, &host, port);
    let _guard = MutexGuard::acquire(&id)?;
    let mut name = wide(&format!("MetroTerm.SshHostPin.v1.{id}"));
    let previous = read_pin(&name)?;
    let entries = previous
        .into_iter()
        .map(|old| (host.clone(), port, old))
        .collect::<Vec<_>>();
    let result = verify_entries(&entries, host.clone(), port, key);
    if accept && matches!(result, Verification::Unknown(_)) {
        write_pin(&mut name, key)?;
        // Never claim trust if the system did not retain the expected key.
        let saved =
            read_pin(&name)?.ok_or_else(|| io::Error::other("Windows SSH pin was not retained"))?;
        if saved.key_data() != key.key_data() {
            return Ok(Verification::Changed {
                offered: identity(host, port, key),
                known_fingerprint: saved.fingerprint(ssh_key::HashAlg::Sha256).to_string(),
            });
        }
        return Ok(Verification::Known);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};
    use windows_sys::Win32::Security::Credentials::CredDeleteW;

    struct TestPin(Vec<u16>);
    impl Drop for TestPin {
        fn drop(&mut self) {
            // SAFETY: this uniquely named test-only credential uses a live, terminated name.
            unsafe { CredDeleteW(self.0.as_ptr(), CRED_TYPE_GENERIC, 0) };
        }
    }

    fn key(second: bool) -> PublicKey {
        PublicKey::from_openssh(if second {
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAM+rvN+ot98qgEN796jTiQfZfG1KaT0PtFDJ/XFSqti"
        } else {
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILM+rvN+ot98qgEN796jTiQfZfG1KaT0PtFDJ/XFSqti"
        })
        .unwrap()
    }

    #[test]
    #[ignore = "requires a Windows user credential store; creates and removes isolated test pins"]
    fn windows_pins_recheck_and_isolate_concurrent_approvals() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("windows-pin-test");
        let id = slot(&path, "example.org", 22);
        let _cleanup = TestPin(wide(&format!("MetroTerm.SshHostPin.v1.{id}")));
        assert!(matches!(
            verify(&path, "EXAMPLE.org", 22, &key(false), false).unwrap(),
            Verification::Unknown(_)
        ));
        assert!(matches!(
            verify(&path, "example.org", 2222, &key(false), false).unwrap(),
            Verification::Unknown(_)
        ));
        assert!(verify(&path, "bad\nhost", 22, &key(false), false).is_err());
        let barrier = Arc::new(Barrier::new(3));
        let threads: Vec<_> = [false, true]
            .into_iter()
            .map(|n| {
                let path = path.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    verify(&path, "example.org", 22, &key(n), true).unwrap()
                })
            })
            .collect();
        barrier.wait();
        let results: Vec<_> = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect();
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Verification::Known))
                .count(),
            1
        );
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Verification::Changed { .. }))
                .count(),
            1
        );
        let a = verify(&path, "EXAMPLE.ORG", 22, &key(false), false).unwrap();
        let b = verify(&path, "example.org", 22, &key(true), true).unwrap();
        assert!(matches!(
            (a, b),
            (Verification::Known, Verification::Changed { .. })
                | (Verification::Changed { .. }, Verification::Known)
        ));
    }
}
