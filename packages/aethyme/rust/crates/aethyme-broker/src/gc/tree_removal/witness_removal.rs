//! Removing a tree that has a verified witness.

use super::*;

impl PinnedTreeRemoval {
    /// Remove this tree only after validating the retained witness bytes.
    ///
    /// The callback receives bytes read through the pinned root directory
    /// descriptor after the file's identity and bounded size are checked, and
    /// before the first unlink. It can bind removal to an owner's recorded
    /// marker payload. This is a point-in-time check; callers must still use
    /// the broker's cooperative writer rules because an unrelated process can
    /// rewrite the witness after validation.
    pub(crate) fn remove_verified_witness<F>(
        self,
        witness_name: &str,
        deadline: Option<Instant>,
        validate: F,
    ) -> io::Result<TreeRemoval>
    where
        F: FnOnce(&[u8]) -> io::Result<()>,
    {
        self.remove_verified_witness_with_progress(witness_name, deadline, validate)
            .map(|(outcome, _entries_reclaimed)| outcome)
            .map_err(|error| error.source)
    }

    /// Validate the witness and preserve successful unlink counts on every
    /// outcome, including interruption and later failure. A refused witness
    /// reports zero progress because validation precedes every mutation.
    pub(crate) fn remove_verified_witness_with_progress<F>(
        self,
        witness_name: &str,
        deadline: Option<Instant>,
        validate: F,
    ) -> Result<(TreeRemoval, usize), TreeRemovalError>
    where
        F: FnOnce(&[u8]) -> io::Result<()>,
    {
        self.remove_verified_witness_with_progress_and_guard(
            witness_name,
            deadline,
            validate,
            || Ok(()),
        )
    }

    pub(crate) fn remove_verified_witness_with_progress_and_guard<F, M>(
        self,
        _witness_name: &str,
        _deadline: Option<Instant>,
        _validate: F,
        mut _before_mutation: M,
    ) -> Result<(TreeRemoval, usize), TreeRemovalError>
    where
        F: FnOnce(&[u8]) -> io::Result<()>,
        M: FnMut() -> io::Result<()>,
    {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            self.0.remove_verified_witness_with_progress_and_guard(
                _witness_name,
                _deadline,
                _validate,
                &mut _before_mutation,
            )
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

    /// As above, but refuses non-directory entries that are neither regular
    /// files nor symlinks. Preparation-cache rotation uses this narrower
    /// policy because an incomplete size inventory cannot establish that
    /// special filesystem nodes are disposable.
    pub(crate) fn remove_verified_witness_with_progress_and_guard_refusing_special_nodes<F, M>(
        self,
        _witness_name: &str,
        _deadline: Option<Instant>,
        _validate: F,
        _before_mutation: M,
    ) -> Result<(TreeRemoval, usize), TreeRemovalError>
    where
        F: FnOnce(&[u8]) -> io::Result<()>,
        M: FnMut() -> io::Result<()>,
    {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let mut before_mutation = _before_mutation;
            self.0
                .remove_verified_witness_with_progress_and_guard_refusing_special_nodes(
                    _witness_name,
                    _deadline,
                    _validate,
                    &mut before_mutation,
                )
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
}
