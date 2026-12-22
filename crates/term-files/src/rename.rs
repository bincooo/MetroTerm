//! Atomic no-overwrite rename for local file operations.

#[cfg(target_os = "linux")]
pub fn rename_without_overwrite(
    source: &std::path::Path,
    dest: &std::path::Path,
) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(source.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid source path")
    })?;
    let to = std::ffi::CString::new(dest.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid destination path")
    })?;
    // Atomic no-replace rename: never overwrite a file that appeared after the UI check.
    // SAFETY: `from`/`to` 是 `CString`，其 `as_ptr()` 指向以 NUL 结尾的有效路径且在此调用期间存活；
    // `AT_FDCWD` 与 `RENAME_NOREPLACE` 为合法常量。失败时返回非 0 并由下方处理。
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(target_os = "macos")]
pub fn rename_without_overwrite(
    source: &std::path::Path,
    dest: &std::path::Path,
) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(source.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid source path")
    })?;
    let to = std::ffi::CString::new(dest.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid destination path")
    })?;
    // SAFETY: `from`/`to` 是 `CString`，其 `as_ptr()` 指向以 NUL 结尾的有效路径且在此调用期间存活；
    // `RENAME_EXCL` 为合法常量。失败时返回非 0 并由下方处理。
    let rc = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(windows)]
pub fn rename_without_overwrite(
    source: &std::path::Path,
    dest: &std::path::Path,
) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    // SAFETY: `MoveFileW` 是 kernel32 的标准导出函数，签名与 Win32 文档一致
    // （两个指向 NUL 结尾 UTF-16 字符串的指针，返回 i32）。仅在 `#[cfg(windows)]` 下声明。
    unsafe extern "system" {
        fn MoveFileW(existing: *const u16, new: *const u16) -> i32;
    }
    let from: Vec<u16> = source.as_os_str().encode_wide().collect();
    let to: Vec<u16> = dest.as_os_str().encode_wide().collect();
    if from.contains(&0) || to.contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "path contains NUL",
        ));
    }
    let from: Vec<_> = from.into_iter().chain(std::iter::once(0)).collect();
    let to: Vec<_> = to.into_iter().chain(std::iter::once(0)).collect();
    // MoveFileW without REPLACE_EXISTING fails when destination exists.
    // SAFETY: `from`/`to` 均已在下方追加 NUL 终止符，`as_ptr()` 指向合法的 NUL 结尾 UTF-16 缓冲区，
    // 且在此调用期间存活。失败时返回 0 并由下方处理。
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn rename_without_overwrite(
    _source: &std::path::Path,
    _dest: &std::path::Path,
) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "safe rename is not supported on this platform",
    ))
}
