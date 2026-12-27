//! Lock repository binding.

use super::*;

/// Serialize root reservation/publication with the fresh-database bootstrap
/// protocol. The caller holds the returned file for the whole state change.
#[cfg(unix)]
pub(crate) fn acquire_repository_binding_lock(
    repo_root: &Path,
    requested_db_path: &Path,
) -> Result<std::fs::File, BrokerError> {
    unix::acquire_repository_binding_lock(repo_root, requested_db_path)
}

#[cfg(unix)]
pub(crate) fn acquire_repository_binding_lock_for_explicit_recovery(
    repo_root: &Path,
    requested_db_path: &Path,
) -> Result<std::fs::File, BrokerError> {
    unix::acquire_repository_binding_lock_for_explicit_recovery(repo_root, requested_db_path)
}

#[cfg(not(unix))]
pub(crate) fn acquire_repository_binding_lock_for_explicit_recovery(
    _repo_root: &Path,
    _requested_db_path: &Path,
) -> Result<std::fs::File, BrokerError> {
    Err(BrokerError::InvalidRepositoryWorktreeBinding(
        "explicit repository binding recovery requires Unix no-follow filesystem checks".to_owned(),
    ))
}

#[cfg(not(unix))]
pub(crate) fn acquire_repository_binding_lock(
    _repo_root: &Path,
    _requested_db_path: &Path,
) -> Result<std::fs::File, BrokerError> {
    Err(BrokerError::InvalidRepositoryWorktreeBinding(
        "repository worktree binding writes require Unix no-follow identity checks".to_owned(),
    ))
}
