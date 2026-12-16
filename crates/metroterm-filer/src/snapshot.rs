//! Best-effort identity snapshots from a local directory listing.
use std::fs::Metadata;
use std::time::SystemTime;

/// Not a lock: concurrent replacements can still occur after a comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileSnapshot {
    kind: std::fs::FileType,
    size: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, u32, i64, i64),
    #[cfg(windows)]
    identity: (u64, u32),
}
impl FileSnapshot {
    #[must_use]
    pub fn from_metadata(meta: &Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        #[cfg(windows)]
        use std::os::windows::fs::MetadataExt;
        Self {
            kind: meta.file_type(),
            size: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            identity: (
                meta.dev(),
                meta.ino(),
                meta.mode(),
                meta.ctime(),
                meta.ctime_nsec(),
            ),
            #[cfg(windows)]
            identity: (meta.creation_time(), meta.file_attributes()),
        }
    }
    #[must_use]
    pub fn matches(&self, meta: &Metadata) -> bool {
        *self == Self::from_metadata(meta)
    }
}
