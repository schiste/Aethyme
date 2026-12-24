//! File identity and the pinned log directory.

use super::*;

/// The unlink gate of one pass: `before` asks permission (false stops the
/// pass), `after` reports one removal and its bytes.
pub(crate) struct Pacing<'a> {
    pub(crate) before: &'a mut dyn FnMut(Option<Instant>) -> bool,
    pub(crate) after: &'a mut dyn FnMut(u64),
}

#[cfg(unix)]
pub(super) fn identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .ok()
        .map(|metadata| (metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
pub(super) fn identity(path: &Path) -> Option<(u64, u64)> {
    std::fs::metadata(path).ok().map(|_| (0, 0))
}

/// The gate log directory as one pass resolved it: a real directory inside
/// the repository, with the device and inode it had then. The orphan lane and
/// the aged-row expiry lane both unlink only through this.
pub(crate) struct GateDir {
    pub(super) resolved: std::path::PathBuf,
    pub(super) captured: (u64, u64),
}

/// What a row's log path is, judged against the directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LogState {
    /// No such file: nothing to unlink.
    Missing,
    /// A regular file directly inside the gate log directory (byte length).
    Safe(u64),
    /// A link, a non-regular entry, a file outside the directory, or a path
    /// that cannot be inspected: never unlinked.
    Unsafe(&'static str),
}
