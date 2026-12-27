//! Checks shared by the open and lifecycle paths.

use super::*;

/// Capability proving that a database belongs to the private fresh-stage
/// bootstrap path. Only this module can construct it, after it has established
/// exclusive stage ownership and before publishing the final database name.
pub(in super::super) struct FreshDatabaseStagePermit {
    pub(super) _private: (),
}

#[cfg(unix)]
pub(in super::super) fn fresh_database_stage_permit() -> FreshDatabaseStagePermit {
    FreshDatabaseStagePermit { _private: () }
}

pub(super) fn canonical_main_root(repo_root: &Path) -> Result<PathBuf, BrokerError> {
    let repo = crate::git::GitRepo::discover(repo_root).map_err(|error| {
        BrokerError::InvalidRepositoryWorktreeBinding(format!(
            "could not resolve repository root: {error}"
        ))
    })?;
    let main_root = repo.main_root().map_err(|error| {
        BrokerError::InvalidRepositoryWorktreeBinding(format!(
            "could not resolve main repository root: {error}"
        ))
    })?;
    std::fs::canonicalize(&main_root).map_err(|source| BrokerError::Io {
        path: main_root,
        source,
    })
}

pub(super) fn session_abandonment_snapshot_matches(expected: &Session, current: &Session) -> bool {
    expected.id == current.id
        && expected.cleanup_state == crate::SessionCleanupState::Open
        && current.cleanup_state == crate::SessionCleanupState::Open
        && expected.status == current.status
        && expected.created_at == current.created_at
        && expected.updated_at == current.updated_at
        && expected.last_activity_at == current.last_activity_at
        && expected.pid == current.pid
        && expected.worktree_path == current.worktree_path
}

// The repository-aware mutable open is the enrollment boundary, including
// callers that use BrokerStore directly. Resolve gate scope before reaching
// this helper; enroll before SQLite can create or migrate any file.
pub(super) fn enroll_repository_graph_fence(repo_root: &Path) -> Result<(), BrokerError> {
    let enroll = || -> std::io::Result<()> {
        let root = repo_root.canonicalize()?;
        for (depth, ancestor) in root.ancestors().enumerate() {
            if depth >= 256 {
                return Err(std::io::Error::other(
                    "Git metadata search exceeds component budget",
                ));
            }
            let git = ancestor.join(".git");
            match std::fs::symlink_metadata(&git) {
                Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                    return aethyme_graph_storage::mark_broker_managed_graph(&git);
                }
                Ok(_) => {
                    let common =
                        crate::git::with_git_deadline(std::time::Duration::from_secs(1), || {
                            crate::git::GitRepo::discover(&root)?.git_common_dir()
                        })
                        .map_err(std::io::Error::other)?;
                    return aethyme_graph_storage::mark_broker_managed_graph(&common);
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        // Explicit repository-less stores remain useful for isolated ledgers.
        // They have no Git canonical graph publication namespace to enroll.
        Ok(())
    };
    enroll().map_err(|source| BrokerError::Io {
        path: repo_root.to_path_buf(),
        source,
    })
}
