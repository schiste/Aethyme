//! What stands at a checkout path, and pending intents, before removal.

use super::*;

impl Broker {
    /// A durable archive-removal intent must be consumed by its matching
    /// archive recovery path. Ordinary cleanup, including forced cleanup, may
    /// not bypass an unreadable or unresolved intent.
    pub(super) fn refuse_pending_archive_cleanup_intent(
        &self,
        session: &Session,
        deadline: std::time::Instant,
    ) -> Result<(), BrokerOpError> {
        let intent = crate::archive_cleanup::read_pending_for_session(
            self.main_root(),
            session.id,
            deadline,
        )
        .map_err(|reason| BrokerOpError::DirtyWorktree {
            id: session.id,
            reason: format!(
                "archive cleanup state could not be verified; preserved the checkout for inspection: {reason}"
            ),
        })?;
        let Some(intent) = intent else {
            return Ok(());
        };

        let current_root = self.main_root().canonicalize().map_err(|error| {
            BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: format!(
                    "archive cleanup intent repository identity could not be verified; preserved the checkout: {error}"
                ),
            }
        })?;
        let common_dir = self.main_git_common_dir().map_err(|error| {
            BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: format!(
                    "archive cleanup intent repository identity could not be verified; preserved the checkout: {error}"
                ),
            }
        })?;
        let repository_key = crate::host_state::repository_key(&current_root, Some(&common_dir));
        let current_root = current_root.to_string_lossy().into_owned();
        if intent.repository_root != current_root
            || intent.repository_key != repository_key
            || intent.worktree_path != session.worktree_path
            || intent.branch_ref != format!("refs/heads/{}", session.branch)
        {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: "a pending archive cleanup intent does not match this session; preserved the checkout and archive for inspection".into(),
            });
        }
        Err(BrokerOpError::DirtyWorktree {
            id: session.id,
            reason: "a durable archive cleanup intent is pending; preserved the checkout and archive for verified recovery".into(),
        })
    }
}

/// Whether a session's checkout path holds a retired checkout's tombstone
/// (see `super::tombstone`), counted so a lap shows how often the cleanup
/// and orphan lanes met one.
pub(super) fn tombstone_at_checkout_path(path: &Path) -> bool {
    let tombstone = super::super::tombstone::is_checkout_tombstone(path);
    if tombstone {
        crate::phase_telemetry::add(
            "checkout_cleanup_tombstone_skipped",
            std::time::Duration::ZERO,
        );
    }
    tombstone
}

pub(super) fn worktree_path_is_real_directory(
    path: &Path,
    session_id: i64,
) -> Result<bool, BrokerOpError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            Err(BrokerOpError::DirtyWorktree {
                id: session_id,
                reason: format!(
                    "worktree path {} is not a real directory; preserved the path and session, and did not delete the branch",
                    path.display()
                ),
            })
        }
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(BrokerError::Io {
            path: path.to_path_buf(),
            source,
        }
        .into()),
    }
}

pub(super) fn require_worktree_path_absent(
    path: &Path,
    session_id: i64,
) -> Result<(), BrokerOpError> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(BrokerOpError::DirtyWorktree {
            id: session_id,
            reason: format!(
                "Git reported worktree removal but {} still exists; preserved the path, branch, and session for inspection",
                path.display()
            ),
        }),
        Err(source) => Err(BrokerError::Io {
            path: path.to_path_buf(),
            source,
        }
        .into()),
    }
}
