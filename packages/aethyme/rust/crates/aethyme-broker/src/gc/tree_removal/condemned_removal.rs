//! Removing a condemned tree.

use super::*;

/// Remove a path after pinning it. Registered orphan apply should instead keep
/// a `PinnedTreeRemoval` inside its claim and invoke that handle directly.
pub(crate) fn remove_condemned_tree(
    _dir: &Path,
    _keep_until_last: Option<&str>,
    _deadline: Option<Instant>,
) -> io::Result<TreeRemoval> {
    remove_condemned_tree_with_progress(_dir, _keep_until_last, _deadline)
        .map(|(outcome, _entries_reclaimed)| outcome)
        .map_err(|error| error.source)
}

/// Remove a path after pinning it and preserve the number of successful
/// unlinks even when the deadline interrupts removal or a later operation
/// fails. A missing final leaf is complete with zero progress; an unavailable
/// parent remains an error.
pub(crate) fn remove_condemned_tree_with_progress(
    dir: &Path,
    keep_until_last: Option<&str>,
    deadline: Option<Instant>,
) -> Result<(TreeRemoval, usize), TreeRemovalError> {
    remove_condemned_tree_with_progress_and_guard(dir, keep_until_last, deadline, || Ok(()))
}

pub(crate) fn remove_condemned_tree_with_progress_and_guard<M>(
    _dir: &Path,
    _keep_until_last: Option<&str>,
    _deadline: Option<Instant>,
    mut _before_mutation: M,
) -> Result<(TreeRemoval, usize), TreeRemovalError>
where
    M: FnMut() -> io::Result<()>,
{
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        match unix::PinnedTreeRemoval::open_optional(_dir) {
            Ok(Some(tree)) => tree.remove_with_progress_and_guard(
                _keep_until_last,
                _deadline,
                &mut _before_mutation,
            ),
            Ok(None) => Ok((TreeRemoval::Complete, 0)),
            Err(source) => Err(TreeRemovalError {
                source,
                entries_reclaimed: 0,
            }),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Err(TreeRemovalError {
            source: unsupported_platform(),
            entries_reclaimed: 0,
        })
    }
}

/// As above, and return logical regular-file lengths observed during traversal
/// for entries whose unlink succeeded. Concurrent writes may change those
/// lengths before unlink; this does not estimate physical space recovered.
/// Errors preserve the existing entry count but leave byte accounting
/// incomplete to the caller.
pub(crate) fn remove_condemned_tree_with_progress_and_observed_file_bytes_and_guard<M>(
    _dir: &Path,
    _keep_until_last: Option<&str>,
    _deadline: Option<Instant>,
    mut _before_mutation: M,
) -> Result<(TreeRemoval, usize, u64), TreeRemovalError>
where
    M: FnMut() -> io::Result<()>,
{
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        match unix::PinnedTreeRemoval::open_optional(_dir) {
            Ok(Some(tree)) => tree.remove_with_progress_and_observed_file_bytes_and_guard(
                _keep_until_last,
                _deadline,
                &mut _before_mutation,
            ),
            Ok(None) => Ok((TreeRemoval::Complete, 0, 0)),
            Err(source) => Err(TreeRemovalError {
                source,
                entries_reclaimed: 0,
            }),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Err(TreeRemovalError {
            source: unsupported_platform(),
            entries_reclaimed: 0,
        })
    }
}
