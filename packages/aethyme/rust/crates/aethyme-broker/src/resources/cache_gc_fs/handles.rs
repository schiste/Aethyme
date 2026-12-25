//! Open directory handles and what they hold.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) struct CacheRoot {
    pub(super) path: PathBuf,
    pub(super) fd: OwnedFd,
    pub(super) identity: CacheFsIdentity,
    pub(super) device: u64,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) struct Entry {
    pub(super) name: OsString,
    pub(super) c_name: CString,
    pub(super) stat: libc::stat,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) struct TreeMeasure {
    pub(super) bytes: u64,
    pub(super) inodes: u64,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CompletionMarker {
    pub(super) identity: CacheFsIdentity,
    pub(super) modified: SystemTime,
    pub(super) last_used_at_ms: Option<i64>,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) type OpenedBuildDirectory = (OwnedFd, libc::stat, OwnedFd, CString, PathBuf);
