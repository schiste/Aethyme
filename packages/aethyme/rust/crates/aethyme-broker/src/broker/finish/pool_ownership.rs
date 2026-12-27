//! Whether a path belongs to a worktree pool the broker owns, whatever session
//! recorded it.

use super::*;

impl Broker {
    /// Whether `path` is a direct child of a worktree pool the broker owns
    /// for this repository (the legacy root, or a root whose marker names
    /// it), whatever session recorded it. Never the primary checkout.
    pub(in crate::broker) fn is_broker_pool_child_checked(
        &self,
        path: &Path,
    ) -> Result<bool, GitError> {
        if path == self.main_root.as_path() {
            return Ok(false);
        }
        let Some(parent) = path.parent() else {
            return Ok(false);
        };
        let parent = canonical_path_or_missing(parent)?;
        let legacy = canonical_path_or_missing(&self.legacy_broker_worktree_root())?;
        Ok(parent == legacy || self.worktree_root_marker_matches_checked(&parent)?)
    }

    /// Whether `path` is a checkout of this repository directly inside a
    /// pool the broker owns, whatever session recorded it. This does not
    /// prove who made it: an adopted session's caller needs its own proof.
    pub(in crate::broker) fn is_broker_pool_checkout_checked(
        &self,
        path: &Path,
    ) -> Result<bool, GitError> {
        if !self.is_broker_pool_child_checked(path)? {
            return Ok(false);
        }
        let Some(parent) = path.parent() else {
            return Ok(false);
        };
        let parent = canonical_path_or_missing(parent)?;
        match std::fs::symlink_metadata(path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(error) => return Err(ownership_inspection_error(path, "inspect", error)),
        }
        let canonical_path = canonical_path_or_missing(path)?;
        if canonical_path.parent() != Some(parent.as_path()) {
            return Ok(false);
        }
        // A status in the busiest repository asked Git this about 394 times,
        // mostly for pool directories with no `.git` at all (retired and
        // stripped checkouts) or with a pointer to a removed Git directory.
        // Git cannot find a checkout in either, so its answer is an error,
        // and the error branch below is taken without starting it. Only an
        // open Git deadline allows this, so a timeout still reads as one.
        let probed = match GitRepo::checkout_discovery_certainly_fails(&canonical_path) {
            Some(failure) => {
                crate::phase_telemetry::add(failure.counter(), std::time::Duration::ZERO);
                Err(GitError::NotARepository {
                    path: canonical_path.clone(),
                })
            }
            None => GitRepo::worktree_common_dir(&canonical_path),
        };
        let actual = match probed {
            Ok(common_dir) => common_dir,
            Err(inspection_error) => {
                // The pointer is independent evidence only if it names this
                // repository and its gitdir is actually gone. A timeout or
                // other Git failure while the gitdir still exists must remain
                // unavailable, not become an ownership refusal or approval.
                if self
                    .is_orphaned_worktree_of_this_repository_checked(&canonical_path)
                    .unwrap_or(false)
                {
                    return Ok(true);
                }
                return Err(inspection_error);
            }
        };
        let expected = self.main_git_common_dir()?;
        Ok(actual == expected)
    }
}
