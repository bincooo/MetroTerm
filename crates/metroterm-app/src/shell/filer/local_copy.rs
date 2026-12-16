//! Local no-overwrite copy with bounded, iterative traversal.
use super::local_batch::same_source;
use std::{fs::Metadata, io, path::Path};

const MAX_NODES: usize = 10_000;
const MAX_DEPTH: usize = 32;

pub(in crate::shell) fn copy_filer_entry_checked(
    source: &Path,
    dest: &Path,
    expected: Option<&Metadata>,
) -> io::Result<()> {
    let mut stack = vec![(
        source.to_owned(),
        dest.to_owned(),
        expected.cloned(),
        0usize,
    )];
    let mut visited = 0usize;
    while let Some((source, dest, expected, depth)) = stack.pop() {
        visited += 1;
        if visited > MAX_NODES || depth > MAX_DEPTH {
            return Err(io::Error::other(
                "Local copy exceeds 10000 entries or depth 32; destination may be partial",
            ));
        }
        let meta = std::fs::symlink_metadata(&source)?;
        if expected
            .as_ref()
            .is_some_and(|before| !same_source(before, &meta))
        {
            return Err(io::Error::other("source changed after preflight"));
        }
        if meta.file_type().is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(std::fs::read_link(&source)?, &dest)?;
            #[cfg(windows)]
            {
                use std::os::windows::fs::{FileTypeExt, symlink_dir, symlink_file};
                let target = std::fs::read_link(&source)?;
                if meta.file_type().is_symlink_dir() {
                    symlink_dir(target, &dest)?;
                } else if meta.file_type().is_symlink_file() {
                    symlink_file(target, &dest)?;
                } else {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "Unknown link type",
                    ));
                }
            }
            #[cfg(not(any(unix, windows)))]
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "copying symlinks is unsupported",
            ));
        } else {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "copying non-link reparse points is unsupported",
                    ));
                }
            }
            if meta.is_dir() {
                std::fs::create_dir(&dest)?;
                for entry in std::fs::read_dir(&source)? {
                    let entry = entry?;
                    if visited + stack.len() >= MAX_NODES {
                        return Err(io::Error::other(
                            "Local copy exceeds 10000 entries; destination may be partial",
                        ));
                    }
                    stack.push((entry.path(), dest.join(entry.file_name()), None, depth + 1));
                }
            } else if meta.is_file() {
                copy_file(&source, &dest, &meta)?;
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "copying special files is unsupported",
                ));
            }
        }
    }
    Ok(())
}

fn copy_file(source: &Path, dest: &Path, meta: &Metadata) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let mut from = options.open(source)?;
    let opened = from.metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if opened.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("source became a reparse point"));
        }
    }
    if !opened.is_file() || !same_source(meta, &opened) {
        return Err(io::Error::other("source changed during copy"));
    }
    let mut to = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)?;
    io::copy(&mut from, &mut to)?;
    // Apply permissions to the created file handle rather than a replaceable path.
    to.set_permissions(meta.permissions())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_too_deep_tree_without_recursing_the_call_stack() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("source");
        std::fs::create_dir(&src).unwrap();
        let mut nested = src.clone();
        for _ in 0..=MAX_DEPTH {
            nested.push("d");
            std::fs::create_dir(&nested).unwrap();
        }
        let result = copy_filer_entry_checked(&src, &root.path().join("copy"), None);
        assert!(result.unwrap_err().to_string().contains("depth 32"));
        assert!(root.path().join("copy").is_dir());
    }
    #[test]
    fn refuses_more_than_10000_nodes() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("source");
        std::fs::create_dir(&src).unwrap();
        for i in 0..MAX_NODES {
            std::fs::File::create(src.join(format!("{i:05}"))).unwrap();
        }
        let error = copy_filer_entry_checked(&src, &root.path().join("copy"), None).unwrap_err();
        assert!(error.to_string().contains("10000"));
        assert_eq!(
            std::fs::read_dir(root.path().join("copy")).unwrap().count(),
            0
        );
    }

    #[cfg(unix)]
    #[test]
    fn nested_symlinks_are_copied_not_followed() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("source");
        std::fs::create_dir(&src).unwrap();
        std::os::unix::fs::symlink("../outside", src.join("link")).unwrap();
        let dest = root.path().join("copy");
        copy_filer_entry_checked(&src, &dest, None).unwrap();
        assert_eq!(
            std::fs::read_link(dest.join("link")).unwrap(),
            Path::new("../outside")
        );
    }
}
