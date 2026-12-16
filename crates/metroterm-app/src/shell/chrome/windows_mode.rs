//! Conservative Windows mode-to-DACL mapping.
//!
//! Windows ACLs do not implement POSIX classes. Canonical deny/allow ACEs can
//! represent many but not all combinations without denying a right to an owner
//! who belongs to the owning group. Unsupported combinations fail closed. ACL
//! changes replace the existing DACL and require an explicit UI warning.

/// A group deny must never subtract a right granted to the owner, who may be
/// a member of the owning group. Other differences use canonical deny ACEs.
pub(in crate::shell) fn representable(mode: u32) -> bool {
    if mode > 0o777 {
        return false;
    }
    let owner = (mode >> 6) & 7;
    let group = (mode >> 3) & 7;
    let other = mode & 7;
    owner & (other & !group) == 0
}

#[cfg(windows)]
mod platform {
    use std::{io, mem, os::windows::ffi::OsStrExt, path::Path, ptr};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE, LocalFree},
        Security::{
            ACL, ACL_REVISION, AddAccessAllowedAce, AddAccessDeniedAce,
            Authorization::{GetSecurityInfo, SE_FILE_OBJECT, SetSecurityInfo},
            CreateWellKnownSid, DACL_SECURITY_INFORMATION, EqualSid, GROUP_SECURITY_INFORMATION,
            GetLengthSid, InitializeAcl, IsValidSid, OWNER_SECURITY_INFORMATION,
            PROTECTED_DACL_SECURITY_INFORMATION, PSID, WinWorldSid,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_APPEND_DATA, FILE_ATTRIBUTE_DEVICE,
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DELETE_CHILD,
            FILE_EXECUTE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_READ_EA, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FILE_TYPE_DISK, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA,
            GetFileInformationByHandle, GetFileType, OPEN_EXISTING, READ_CONTROL, SYNCHRONIZE,
        },
    };
    const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
    struct Handle(windows_sys::Win32::Foundation::HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: valid handle returned by CreateFileW; this guard closes it once.
            unsafe { CloseHandle(self.0) };
        }
    }
    struct Descriptor(*mut core::ffi::c_void);
    impl Drop for Descriptor {
        fn drop(&mut self) {
            // SAFETY: GetSecurityInfo allocated this descriptor with LocalAlloc.
            unsafe { LocalFree(self.0) };
        }
    }
    fn bit_mask(bits: u32, directory: bool) -> u32 {
        let mut rights = 0;
        if bits & 4 != 0 {
            rights |= FILE_READ_DATA | FILE_READ_EA;
        }
        if bits & 2 != 0 {
            rights |= FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_WRITE_EA | FILE_WRITE_ATTRIBUTES;
            if directory {
                rights |= FILE_DELETE_CHILD;
            }
        }
        if bits & 1 != 0 {
            rights |= FILE_EXECUTE;
        }
        rights
    }
    fn os_status(status: u32) -> io::Result<()> {
        if status == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(status as i32))
        }
    }
    fn win_bool(ok: i32) -> io::Result<()> {
        if ok != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    pub fn change(path: &Path, mode: u32) -> io::Result<()> {
        if !super::representable(mode) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Windows cannot safely represent this mode with canonical ACLs",
            ));
        }
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path contains NUL",
            ));
        }
        wide.push(0);
        // MAXIMUM_ALLOWED is deliberately used: documented SetSecurityInfo behaviour
        // suppresses propagation of inheritable ACEs to existing child objects.
        // No delete sharing keeps the opened entry from being renamed during the update.
        let raw = unsafe {
            CreateFileW(
                wide.as_ptr(),
                MAXIMUM_ALLOWED,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                ptr::null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let handle = Handle(raw);
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { mem::zeroed() };
        win_bool(unsafe { GetFileInformationByHandle(handle.0, &mut info) })?;
        if unsafe { GetFileType(handle.0) } != FILE_TYPE_DISK
            || info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DEVICE) != 0
            || info.nNumberOfLinks != 1
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Windows permission changes refuse reparse points, special files, and multiple hard links",
            ));
        }
        let directory = info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0;
        let mut owner: PSID = ptr::null_mut();
        let mut group: PSID = ptr::null_mut();
        let mut sd = ptr::null_mut();
        os_status(unsafe {
            GetSecurityInfo(
                handle.0,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION,
                &mut owner,
                &mut group,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut sd,
            )
        })?;
        if sd.is_null() {
            return Err(io::Error::other("Missing Windows security descriptor"));
        }
        let _sd = Descriptor(sd);
        if owner.is_null()
            || group.is_null()
            || unsafe { IsValidSid(owner) } == 0
            || unsafe { IsValidSid(group) } == 0
        {
            return Err(io::Error::other(
                "Windows owner or primary group SID is missing or invalid",
            ));
        }
        // u64 storage gives the SID and ACL suitable alignment.
        let mut everyone = [0u64; 16];
        let mut sid_size = mem::size_of_val(&everyone) as u32;
        let world = everyone.as_mut_ptr().cast();
        win_bool(unsafe {
            CreateWellKnownSid(WinWorldSid, ptr::null_mut(), world, &mut sid_size)
        })?;
        if unsafe { EqualSid(owner, group) } != 0
            || unsafe { EqualSid(owner, world) } != 0
            || unsafe { EqualSid(group, world) } != 0
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Windows owner, primary group and Everyone must be distinct",
            ));
        }
        // Fixed 8192-byte aligned buffer is far larger than 3 maximum-size SIDs and ACE headers.
        let mut acl_storage = [0u64; 1024];
        let acl = acl_storage.as_mut_ptr().cast::<ACL>();
        win_bool(unsafe {
            InitializeAcl(acl, mem::size_of_val(&acl_storage) as u32, ACL_REVISION)
        })?;
        let owner_bits = (mode >> 6) & 7;
        let group_bits = (mode >> 3) & 7;
        let other_bits = mode & 7;
        // Denies precede all allows, as required for canonical Windows ACLs.
        // Owner denies only rights broader classes would otherwise grant.
        for (sid, bits) in [
            (owner, (group_bits | other_bits) & !owner_bits),
            (group, other_bits & !group_bits),
        ] {
            if bits != 0 {
                win_bool(unsafe {
                    AddAccessDeniedAce(acl, ACL_REVISION, bit_mask(bits, directory), sid)
                })?;
            }
        }
        for (sid, bits) in [
            (owner, owner_bits),
            (group, group_bits),
            (world, other_bits),
        ] {
            // Metadata and synchronization remain available to every trustee. They
            // do not grant file content; owner also has Windows implicit ACL rights.
            let rights =
                bit_mask(bits, directory) | FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE;
            if unsafe { GetLengthSid(sid) } == 0 {
                return Err(io::Error::other("Invalid Windows SID"));
            }
            win_bool(unsafe { AddAccessAllowedAce(acl, ACL_REVISION, rights, sid) })?;
        }
        // Explicitly protected DACL: this replaces all prior explicit and inherited
        // entries. The dialog warns users; do not call without confirmation.
        os_status(unsafe {
            SetSecurityInfo(
                handle.0,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                acl,
                ptr::null(),
            )
        })
    }
}

#[cfg(windows)]
pub(in crate::shell) use platform::change;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepted_modes_respect_posix_classes_even_when_owner_is_in_group() {
        for mode in 0..=0o777 {
            if !representable(mode) {
                continue;
            }
            let owner = (mode >> 6) & 7;
            let group = (mode >> 3) & 7;
            let other = mode & 7;
            let owner_deny = (group | other) & !owner;
            let group_deny = other & !group;
            // Effective rwx rights with canonical denies before unioned allows.
            assert_eq!(
                (owner | group | other) & !(owner_deny | group_deny),
                owner,
                "mode {mode:o}"
            );
            assert_eq!((group | other) & !group_deny, group, "mode {mode:o}");
            assert_eq!(other, mode & 7);
        }
        for mode in [
            0o000, 0o006, 0o007, 0o070, 0o600, 0o640, 0o644, 0o700, 0o750, 0o755, 0o777,
        ] {
            assert!(representable(mode), "mode {mode:o}");
        }
        for mode in [0o704, 0o1000] {
            assert!(!representable(mode));
        }
    }
}
