//! Local-only batch operations. Destinations never overwrite existing entries.
use crate::local_copy::copy_filer_entry_checked;
use crate::rename::rename_without_overwrite;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchAction {
    Delete,
    Copy,
    Move,
    Permissions(u32),
}

/// Validate every path and destination before beginning. Filesystem changes
/// after preflight can still cause partial success and are reported per item.
#[cfg(test)]
fn execute(
    action: BatchAction,
    directory: &Path,
    sources: &[PathBuf],
    destination: Option<&Path>,
) -> Result<usize, String> {
    let planned = plan(action, directory, sources, destination, None)?;
    perform(action, planned)
}

pub fn execute_with_snapshots(
    action: BatchAction,
    directory: &Path,
    sources: &[PathBuf],
    destination: Option<&Path>,
    snapshots: &[crate::domain::FileSnapshot],
) -> Result<usize, String> {
    let planned = plan(action, directory, sources, destination, Some(snapshots))?;
    perform(action, planned)
}

struct PlannedEntry {
    source: PathBuf,
    destination: Option<PathBuf>,
    metadata: std::fs::Metadata,
}

fn plan(
    action: BatchAction,
    directory: &Path,
    sources: &[PathBuf],
    destination: Option<&Path>,
    snapshots: Option<&[crate::domain::FileSnapshot]>,
) -> Result<Vec<PlannedEntry>, String> {
    if snapshots.is_some_and(|values| values.len() != sources.len()) {
        return Err("Selection snapshot is unavailable; refresh and retry.".into());
    }
    if let BatchAction::Permissions(mode) = action {
        if mode > 0o777 {
            return Err("Invalid permission mode.".into());
        }
        #[cfg(windows)]
        if !crate::windows_mode::representable(mode) {
            return Err("Windows cannot safely represent this mode with canonical ACLs.".into());
        }
    }
    if sources.is_empty() || sources.len() > 250 {
        return Err("Select between 1 and 250 items.".into());
    }
    let mut seen = HashSet::new();
    let target = if matches!(action, BatchAction::Delete | BatchAction::Permissions(_)) {
        None
    } else {
        let target = destination.ok_or("A destination folder is required.")?;
        let target = if target.is_absolute() {
            target.to_path_buf()
        } else {
            directory.join(target)
        };
        if !target.is_dir() {
            return Err("The destination folder does not exist.".into());
        }
        Some(target.canonicalize().map_err(|e| e.to_string())?)
    };
    let mut planned = Vec::with_capacity(sources.len());
    for (index, source) in sources.iter().enumerate() {
        if source.parent() != Some(directory) || !seen.insert(source.clone()) {
            return Err("Selected paths are not distinct children of the current folder.".into());
        }
        let meta =
            std::fs::symlink_metadata(source).map_err(|e| format!("{}: {e}", source.display()))?;
        if snapshots.is_some_and(|values| !values[index].matches(&meta)) {
            return Err(format!(
                "{}: source changed since listing; refresh and retry",
                source.display()
            ));
        }
        if matches!(action, BatchAction::Permissions(_)) && meta.file_type().is_symlink() {
            return Err(format!(
                "{}: changing symlink permissions is not supported",
                source.display()
            ));
        }
        let destination = if let Some(target) = target.as_ref() {
            let name = source.file_name().ok_or("Invalid source path.")?;
            let dest = target.join(name);
            match std::fs::symlink_metadata(&dest) {
                Ok(_) => return Err(format!("{}: destination already exists", dest.display())),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(format!("{}: {error}", dest.display())),
            }
            if meta.is_dir()
                && target.starts_with(source.canonicalize().map_err(|e| e.to_string())?)
            {
                return Err("A folder cannot be copied or moved inside itself.".into());
            }
            Some(dest)
        } else {
            None
        };
        planned.push(PlannedEntry {
            source: source.clone(),
            destination,
            metadata: meta,
        });
    }
    Ok(planned)
}

pub fn same_source(before: &std::fs::Metadata, now: &std::fs::Metadata) -> bool {
    crate::domain::FileSnapshot::from_metadata(before).matches(now)
}

fn perform(action: BatchAction, planned: Vec<PlannedEntry>) -> Result<usize, String> {
    let mut completed = 0;
    let mut failures = Vec::new();
    for item in planned {
        let source = &item.source;
        let result = (|| {
            let current = std::fs::symlink_metadata(source)?;
            if !same_source(&item.metadata, &current) {
                return Err(std::io::Error::other(
                    "Source changed after preflight; refresh and retry",
                ));
            }
            match action {
                BatchAction::Delete => remove_entry(source, &item.metadata),
                BatchAction::Copy => {
                    let destination = item.destination.as_deref().ok_or_else(|| {
                        std::io::Error::other("Missing destination after preflight")
                    })?;
                    copy_filer_entry_checked(source, destination, Some(&item.metadata))
                }
                BatchAction::Permissions(mode) => change_permissions(source, mode),
                BatchAction::Move => {
                    let destination = item.destination.as_deref().ok_or_else(|| {
                        std::io::Error::other("Missing destination after preflight")
                    })?;
                    rename_without_overwrite(source, destination)
                }
            }
        })();
        match result {
            Ok(()) => completed += 1,
            Err(error) => failures.push(format!("{}: {error}", source.display())),
        }
    }
    if failures.is_empty() {
        Ok(completed)
    } else {
        Err(format!(
            "{completed} completed, {} failed: {}",
            failures.len(),
            failures.join("; ")
        ))
    }
}

fn remove_entry(path: &Path, metadata: &std::fs::Metadata) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::{FileTypeExt, MetadataExt};
        if metadata.file_attributes() & 0x400 != 0 {
            if metadata.file_type().is_symlink_dir() {
                return std::fs::remove_dir(path);
            }
            if !metadata.file_type().is_symlink_file() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "Removing non-link reparse points is unsupported",
                ));
            }
        }
    }
    if metadata.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

#[cfg(target_os = "linux")]
fn change_permissions(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    };
    let original = std::fs::symlink_metadata(path)?;
    if original.file_type().is_symlink() || !(original.is_file() || original.is_dir()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Only regular files and directories are supported",
        ));
    }
    // O_PATH requires no read access, so mode 000 can be changed back by the owner.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let opened = file.metadata()?;
    if opened.file_type().is_symlink()
        || (original.dev(), original.ino()) != (opened.dev(), opened.ino())
    {
        return Err(std::io::Error::other(
            "Source changed during permission update",
        ));
    }
    // fchmodat2 on the pinned O_PATH handle avoids following a replacement path.
    // SAFETY: `file.as_raw_fd()` 是仍存活的 O_PATH fd；`c""` 是合法的空 C 字符串指针；
    // `AT_EMPTY_PATH` 表示对 fd 本身生效（路径参数为空）。参数均为整数/有效指针，
    // 失败时返回非 0 并由下方错误分支处理。
    let rc = unsafe {
        libc::syscall(
            libc::SYS_fchmodat2,
            file.as_raw_fd(),
            c"".as_ptr(),
            mode,
            libc::AT_EMPTY_PATH,
        )
    };
    if rc == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if !matches!(
        error.raw_os_error(),
        Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)
    ) {
        return Err(error);
    }
    // Older kernels: procfs resolves this live descriptor to the same inode.
    // If procfs is unavailable or doesn't match, fail closed instead of using the original name.
    let proc_path = std::path::PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
    let proc_meta = std::fs::metadata(&proc_path)?;
    if (opened.dev(), opened.ino()) != (proc_meta.dev(), proc_meta.ino()) {
        return Err(std::io::Error::other(
            "Could not verify pinned file descriptor",
        ));
    }
    std::fs::set_permissions(proc_path, std::fs::Permissions::from_mode(mode))
}

#[cfg(all(unix, not(target_os = "linux")))]
fn change_permissions(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let original = std::fs::symlink_metadata(path)?;
    if original.file_type().is_symlink() || !(original.is_file() || original.is_dir()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Only regular files and directories are supported",
        ));
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    use std::os::unix::fs::MetadataExt;
    let opened = file.metadata()?;
    if (original.dev(), original.ino()) != (opened.dev(), opened.ino()) {
        return Err(std::io::Error::other(
            "Source changed during permission update",
        ));
    }
    file.set_permissions(std::fs::Permissions::from_mode(mode))
}

#[cfg(windows)]
fn change_permissions(path: &Path, mode: u32) -> std::io::Result<()> {
    crate::windows_mode::change(path, mode)
}

#[cfg(not(any(unix, windows)))]
fn change_permissions(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Permission changes are unsupported on this platform",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn stale_listing_or_missing_snapshot_prevents_batch_start() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("selected");
        std::fs::write(&path, b"old").unwrap();
        let snapshot =
            crate::domain::FileSnapshot::from_metadata(&std::fs::symlink_metadata(&path).unwrap());
        assert!(
            plan(
                BatchAction::Delete,
                root.path(),
                std::slice::from_ref(&path),
                None,
                Some(std::slice::from_ref(&snapshot))
            )
            .is_ok()
        );
        assert!(
            plan(
                BatchAction::Delete,
                root.path(),
                std::slice::from_ref(&path),
                None,
                Some(&[])
            )
            .is_err()
        );
        std::fs::rename(&path, root.path().join("original")).unwrap();
        std::fs::write(&path, b"new").unwrap();
        assert!(
            plan(
                BatchAction::Delete,
                root.path(),
                std::slice::from_ref(&path),
                None,
                Some(&[snapshot])
            )
            .is_err()
        );
        assert_eq!(std::fs::read(path).unwrap(), b"new");
    }

    #[cfg(unix)]
    #[test]
    fn replacement_after_preflight_is_never_processed() {
        use std::os::unix::fs::PermissionsExt;
        for action in [
            BatchAction::Delete,
            BatchAction::Move,
            BatchAction::Copy,
            BatchAction::Permissions(0o000),
        ] {
            let root = tempfile::tempdir().unwrap();
            let src = root.path().join("src");
            let dst = root.path().join("dst");
            std::fs::create_dir(&src).unwrap();
            std::fs::create_dir(&dst).unwrap();
            let path = src.join("selected");
            std::fs::write(&path, b"old").unwrap();
            let planned =
                plan(action, &src, std::slice::from_ref(&path), Some(&dst), None).unwrap();
            std::fs::rename(&path, src.join("old-kept")).unwrap();
            std::fs::write(&path, b"new").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            let error = perform(action, planned).unwrap_err();
            assert!(error.contains("Source changed after preflight"), "{error}");
            assert_eq!(std::fs::read(&path).unwrap(), b"new");
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert!(!dst.join("selected").exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn copy_rechecks_opened_source_against_preflight_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("source");
        let dest = root.path().join("copy");
        std::fs::write(&path, b"old").unwrap();
        let expected = std::fs::symlink_metadata(&path).unwrap();
        std::fs::rename(&path, root.path().join("original")).unwrap();
        std::fs::write(&path, b"new").unwrap();
        assert!(copy_filer_entry_checked(&path, &dest, Some(&expected)).is_err());
        assert!(!dest.exists());
    }

    #[test]
    fn preflight_refuses_conflicts_and_does_not_change_any_sources() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("src");
        let dst = root.path().join("dst");
        std::fs::create_dir(&src).unwrap();
        std::fs::create_dir(&dst).unwrap();
        let a = src.join("a");
        let b = src.join("b");
        std::fs::write(&a, b"one").unwrap();
        std::fs::write(&b, b"two").unwrap();
        std::fs::write(dst.join("b"), b"untouched").unwrap();
        assert!(execute(BatchAction::Copy, &src, &[a.clone(), b.clone()], Some(&dst)).is_err());
        assert!(!dst.join("a").exists());
        assert_eq!(std::fs::read(dst.join("b")).unwrap(), b"untouched");
        std::fs::remove_file(dst.join("b")).unwrap();
        assert_eq!(
            execute(BatchAction::Copy, &src, &[a.clone(), b.clone()], Some(&dst)).unwrap(),
            2
        );
        assert_eq!(std::fs::read(dst.join("a")).unwrap(), b"one");
        assert_eq!(
            execute(BatchAction::Delete, &src, &[a, b], None).unwrap(),
            2
        );
    }
    #[test]
    fn refuses_unrelated_paths_duplicates_and_self_descendants() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("src");
        std::fs::create_dir(&src).unwrap();
        let folder = src.join("nested");
        std::fs::create_dir(&folder).unwrap();
        let child = folder.join("child");
        std::fs::create_dir(&child).unwrap();
        assert!(
            execute(
                BatchAction::Copy,
                &src,
                std::slice::from_ref(&folder),
                Some(&child)
            )
            .is_err()
        );
        assert!(
            execute(
                BatchAction::Delete,
                &src,
                &[folder.clone(), folder.clone()],
                None
            )
            .is_err()
        );
        assert!(execute(BatchAction::Delete, &src, &[child], None).is_err());
        assert!(folder.exists());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn owner_can_restore_mode_zero_without_read_permission() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("unreadable");
        std::fs::write(&file, b"content").unwrap();
        change_permissions(&file, 0o000).unwrap();
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0
        );
        change_permissions(&file, 0o600).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"content");
        let dir = root.path().join("unreadable-dir");
        std::fs::create_dir(&dir).unwrap();
        change_permissions(&dir, 0o000).unwrap();
        change_permissions(&dir, 0o700).unwrap();
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[cfg(unix)]
    #[test]
    fn denied_directory_reports_errors_without_overwriting() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("src");
        let dst = root.path().join("dst");
        std::fs::create_dir(&src).unwrap();
        std::fs::create_dir(&dst).unwrap();
        let a = src.join("a");
        let b = src.join("b");
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o500)).unwrap();
        let result = execute(BatchAction::Copy, &src, &[a.clone(), b.clone()], Some(&dst));
        std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o700)).unwrap();
        if unsafe { libc::geteuid() } != 0 {
            assert!(result.is_err());
            assert!(!dst.join("a").exists());
            assert!(!dst.join("b").exists());
        }
        assert!(a.exists() && b.exists());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires Windows symlink creation privileges or developer mode"]
    fn windows_directory_symlink_is_copied_and_deleted_without_traversing_target() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("src");
        let dst = root.path().join("dst");
        let target = root.path().join("target");
        std::fs::create_dir(&src).unwrap();
        std::fs::create_dir(&dst).unwrap();
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("protected"), b"safe").unwrap();
        let link = src.join("link");
        std::os::windows::fs::symlink_dir(&target, &link).unwrap();
        assert_eq!(
            execute(
                BatchAction::Copy,
                &src,
                std::slice::from_ref(&link),
                Some(&dst)
            )
            .unwrap(),
            1
        );
        assert!(
            std::fs::symlink_metadata(dst.join("link"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            execute(BatchAction::Delete, &src, std::slice::from_ref(&link), None).unwrap(),
            1
        );
        assert_eq!(std::fs::read(target.join("protected")).unwrap(), b"safe");
    }

    #[cfg(unix)]
    #[test]
    fn delete_link_does_not_delete_its_target() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("src");
        std::fs::create_dir(&src).unwrap();
        let target = root.path().join("outside");
        std::fs::write(&target, b"safe").unwrap();
        let link = src.join("link");
        let file = src.join("file");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        std::fs::write(&file, b"file").unwrap();
        assert_eq!(
            execute(BatchAction::Delete, &src, &[link, file], None).unwrap(),
            2
        );
        assert_eq!(std::fs::read(target).unwrap(), b"safe");
    }

    #[cfg(unix)]
    #[test]
    fn batch_permissions_modify_only_regular_entries_and_refuse_symlinks() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a");
        let b = root.path().join("b");
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        assert_eq!(
            execute(
                BatchAction::Permissions(0o640),
                root.path(),
                &[a.clone(), b.clone()],
                None
            )
            .unwrap(),
            2
        );
        assert_eq!(
            std::fs::metadata(&a).unwrap().permissions().mode() & 0o777,
            0o640
        );
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&a, &link).unwrap();
        assert!(
            execute(
                BatchAction::Permissions(0o600),
                root.path(),
                &[a.clone(), link],
                None
            )
            .is_err()
        );
        assert_eq!(
            std::fs::metadata(&a).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    #[cfg(unix)]
    #[test]
    fn special_files_are_never_opened_for_copy() {
        use std::os::unix::ffi::OsStrExt;
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("src");
        let dst = root.path().join("dst");
        std::fs::create_dir(&src).unwrap();
        std::fs::create_dir(&dst).unwrap();
        let fifo = src.join("fifo");
        let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(execute(BatchAction::Copy, &src, &[fifo], Some(&dst)).is_err());
        assert!(!dst.join("fifo").exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn move_never_overwrites_and_uses_atomic_noreplace() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("src");
        let dst = root.path().join("dst");
        std::fs::create_dir(&src).unwrap();
        std::fs::create_dir(&dst).unwrap();
        let a = src.join("a");
        std::fs::write(&a, b"one").unwrap();
        assert_eq!(
            execute(
                BatchAction::Move,
                &src,
                std::slice::from_ref(&a),
                Some(&dst)
            )
            .unwrap(),
            1
        );
        assert!(!a.exists());
        assert_eq!(std::fs::read(dst.join("a")).unwrap(), b"one");
    }
}
