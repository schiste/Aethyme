//! The directories the walk holds open.

use super::*;

#[derive(Clone)]
pub(super) struct DirectoryBinding {
    pub(super) parent_fd: RawFd,
    pub(super) name: CString,
    pub(super) identity: TreeObjectIdentity,
}

pub(super) struct DirectoryFrame {
    // Owns the descriptor named by `directory_fd` for nested frames. The
    // root descriptor is retained by `PinnedTreeRemoval` instead.
    pub(super) _directory: Option<File>,
    pub(super) directory_fd: RawFd,
    pub(super) binding: Option<DirectoryBinding>,
    pub(super) entries: DirectoryEntries,
}
