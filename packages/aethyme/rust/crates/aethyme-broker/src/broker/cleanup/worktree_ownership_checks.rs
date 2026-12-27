//! Whether a checkout is one this repository and broker own.

use super::*;

impl Broker {
    /// Whether a directory is the remains of a worktree of *this* repository
    /// whose registration is already gone.
    ///
    /// The `.git` file survives the interrupted removal pointing at
    /// `<common dir>/worktrees/<name>`, and that pointer is the evidence. It is
    /// checked rather than trusted for containment -- the caller has already
    /// proven the path sits under the broker-owned root, so this only has to
    /// establish which repository the remains belong to, not that they are safe
    /// to touch.
    pub(in super::super) fn is_orphaned_worktree_of_this_repository_checked(
        &self,
        path: &Path,
    ) -> Result<bool, GitError> {
        let expected = self.main_git_common_dir()?;
        let pointer_path = path.join(".git");
        let Some(pointer) = read_bounded_ownership_witness(&pointer_path)? else {
            return Ok(false);
        };
        let Ok(pointer) = std::str::from_utf8(&pointer) else {
            return Ok(false);
        };
        let Some(gitdir) = pointer.trim().strip_prefix("gitdir:") else {
            return Ok(false);
        };
        let gitdir = PathBuf::from(gitdir.trim());
        let gitdir = if gitdir.is_absolute() {
            gitdir
        } else {
            path.join(gitdir)
        };
        // The gitdir itself is gone -- that is the definition of this state --
        // so compare the `worktrees/<name>` parent it named, not the leaf.
        let Some(worktrees_dir) = gitdir.parent() else {
            return Ok(false);
        };
        if worktrees_dir.file_name() != Some(std::ffi::OsStr::new("worktrees")) {
            return Ok(false);
        }
        let Some(claimed_common_dir) = worktrees_dir.parent() else {
            return Ok(false);
        };
        match std::fs::symlink_metadata(&gitdir) {
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(ownership_inspection_error(&gitdir, "inspect", error)),
        }
        let canonical = |candidate: &Path| match candidate.canonicalize() {
            Ok(path) => Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(candidate.to_path_buf())
            }
            Err(error) => Err(ownership_inspection_error(candidate, "resolve", error)),
        };
        Ok(canonical(claimed_common_dir)? == canonical(&expected)?)
    }

    pub(in super::super) fn worktree_root_marker_matches_checked(
        &self,
        root: &Path,
    ) -> Result<bool, GitError> {
        let marker_path = root.join(WORKTREE_ROOT_MARKER);
        let Some(bytes) = read_bounded_ownership_witness(&marker_path)? else {
            return Ok(false);
        };
        let Ok(marker) = serde_json::from_slice::<WorktreeRootMarker>(&bytes) else {
            return Ok(false);
        };
        if marker.schema_version != WORKTREE_ROOT_SCHEMA_VERSION {
            return Ok(false);
        }
        let common_dir = self.main_git_common_dir()?;
        let repository_key = crate::host_state::repository_key(&self.main_root, Some(&common_dir));
        Ok(marker.repository_key == repository_key && marker.repository_root == self.main_root)
    }

    /// The reason for a cleanup inspection that could not complete. In a
    /// shallow clone the usual cause is a merge-base across the shallow
    /// boundary, which git reports with no message at all, so the reason
    /// names the clone and how to deepen it (#525).
    pub(in super::super) fn cleanup_inspection_failure(
        &self,
        error: &dyn std::fmt::Display,
    ) -> String {
        let mut reason = format!("cleanup inspection failed: {error}");
        if self.repo.is_shallow() {
            reason.push_str(
                " (this repository is a shallow clone, so history older than its \
                 shallow boundary is missing and the session cannot be related to a \
                 delivery target; deepen it with `aethyme broker advanced git --session \
                 <id> --repo <owner/name> --reason \"<authorization>\" -- fetch \
                 --shallow-since=<date> origin <default-branch>`, or `--unshallow`, \
                 then re-plan)",
            );
        }
        reason
    }

    /// An explicitly opted-in adopted retirement may inspect a path outside
    /// Aethyme's managed worktree root only if Git registers that exact real
    /// linked checkout in this repository. Ordinary cleanup never calls this.
    pub(super) fn registered_adopted_worktree_matches(
        &self,
        session: &Session,
        path: &Path,
        deadline: std::time::Instant,
    ) -> Result<bool, BrokerOpError> {
        if session.origin != SessionOrigin::Adopted
            || !path.is_absolute()
            || path == self.main_root.as_path()
            || path != Path::new(&session.worktree_path)
        {
            return Ok(false);
        }
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(source) => {
                return Err(BrokerError::Io {
                    path: path.to_path_buf(),
                    source,
                }
                .into());
            }
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Ok(false);
        }
        let canonical_path = path.canonicalize().map_err(|source| BrokerError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if canonical_path != path {
            return Ok(false);
        }
        let main_root = self
            .main_root
            .canonicalize()
            .map_err(|source| BrokerError::Io {
                path: self.main_root.clone(),
                source,
            })?;
        if canonical_path == main_root {
            return Ok(false);
        }

        let _deadline = crate::git::limit_git_until(deadline);
        let checkout = match GitRepo::discover(&canonical_path) {
            Ok(checkout) => checkout,
            Err(_) => return Ok(false),
        };
        if checkout.root() != canonical_path.as_path() {
            return Ok(false);
        }
        let expected_common = self
            .main_git_common_dir()?
            .canonicalize()
            .map_err(|source| BrokerError::Io {
                path: self.main_root.join(".git"),
                source,
            })?;
        let actual_common = checkout
            .git_common_dir()?
            .canonicalize()
            .map_err(|source| BrokerError::Io {
                path: canonical_path.join(".git"),
                source,
            })?;
        if actual_common != expected_common {
            return Ok(false);
        }

        let head = checkout.head_commit()?;
        let registrations = self.repo.worktree_inventory_for_run()?;
        let matching = registrations
            .iter()
            .filter(|entry| entry.path == canonical_path)
            .collect::<Vec<_>>();
        if matching.len() != 1 {
            return Ok(false);
        }
        let entry = matching[0];
        Ok(!entry.bare
            && !entry.prunable
            && !entry.locked
            && entry.head.as_deref() == Some(head.as_str())
            && entry
                .branch
                .as_deref()
                .is_none_or(|branch| branch.starts_with("refs/heads/")))
    }
}
