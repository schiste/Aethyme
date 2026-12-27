//! An opened trash directory.

use super::*;

pub(crate) fn is_directory(stat: &libc::stat) -> bool {
    stat.st_mode & libc::S_IFMT == libc::S_IFDIR
}

/// The broker trash of one pool, opened and verified.
pub(crate) struct TrashDir {
    pub(super) pool: OwnedFd,
    pub(super) trash: OwnedFd,
    pub(super) path: PathBuf,
}

impl TrashDir {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// The trash directory's own descriptor (opened without following links).
    pub(crate) fn trash_fd(&self) -> RawFd {
        self.trash.as_raw_fd()
    }
}

/// A fresh trash entry name for `session_id`, in the one format the deleter
/// accepts ([`is_broker_entry_name`]).
pub(crate) fn new_entry_name(session_id: i64) -> String {
    format!(
        "{:013}-{session_id}-{}-{}",
        crate::clock::epoch_ms().max(0),
        std::process::id(),
        TRASH_NONCE.fetch_add(1, Ordering::Relaxed)
    )
}
