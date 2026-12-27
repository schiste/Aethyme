//! Removing a pinned tree.

use super::*;

impl PinnedTreeRemoval {
    /// Remove this pinned tree and report logical regular-file lengths observed
    /// during traversal for entries whose unlink succeeded. Concurrent writes
    /// may change the lengths before unlink. Symlinks and directories
    /// contribute zero; hard links count per removed name. This is not physical
    /// space recovered. Existing witness, identity, filesystem and deadline
    /// guards apply.
    pub(crate) fn remove_with_observed_file_bytes(
        self,
        _keep_until_last: Option<&str>,
        _deadline: Option<Instant>,
    ) -> Result<(TreeRemoval, u64), TreeRemovalError> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            self.0
                .remove_with_observed_file_bytes(_keep_until_last, _deadline)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _self = self;
            Err(TreeRemovalError {
                source: unsupported_platform(),
                entries_reclaimed: 0,
            })
        }
    }

    /// Remove this pinned tree, calling `before_mutation` before every
    /// unlink, and report the unlinks made, with fewer syscalls per entry
    /// than the other removals, for a tree nobody else writes to (the
    /// checkout trash):
    ///
    /// - each entry's type comes from the directory listing (`d_type`), and a
    ///   non-directory is unlinked without a prior `fstatat`; an entry whose
    ///   listing type is unknown, or whose unlink fails because it turned out
    ///   to be a directory, is classified by `fstatat` as before;
    /// - a directory is still opened with `O_NOFOLLOW | O_DIRECTORY`, and its
    ///   device, filesystem and mount identities are read from the opened
    ///   descriptor and must match the pinned root's (the same-device rule is
    ///   per directory; a non-directory cannot be a mount point, so `unlinkat`
    ///   on one never crosses a mount);
    /// - the ancestors' identities are re-checked when a directory is opened,
    ///   before every directory is removed, and every
    ///   [`LISTED_TYPE_BINDING_CHECK_EVERY`] unlinks or
    ///   [`LISTED_TYPE_BINDING_CHECK_INTERVAL`], whichever comes first,
    ///   instead of before every unlink.
    ///
    /// Logical file bytes are not observed (no per-entry `stat`); the count
    /// of unlinks is returned.
    pub(crate) fn remove_trusting_listing_types_with_guard<M>(
        self,
        _deadline: Option<Instant>,
        mut _before_mutation: M,
    ) -> Result<(TreeRemoval, usize), TreeRemovalError>
    where
        M: FnMut() -> io::Result<()>,
    {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            self.0
                .remove_trusting_listing_types_with_guard(_deadline, &mut _before_mutation)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _self = self;
            Err(TreeRemovalError {
                source: unsupported_platform(),
                entries_reclaimed: 0,
            })
        }
    }

    /// Remove this exact tree through its retained root and parent handles.
    ///
    /// `keep_until_last` is removed only after every other entry is gone. The
    /// root name is checked against the pinned inode before mutations and
    /// before final `rmdir`, so a replaced or unmounted root is left alone.
    #[cfg(test)]
    pub(crate) fn remove(
        self,
        _keep_until_last: Option<&str>,
        _deadline: Option<Instant>,
    ) -> io::Result<TreeRemoval> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            self.0.remove(_keep_until_last, _deadline, &mut || Ok(()))
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _self = self;
            Err(unsupported_platform())
        }
    }
}
