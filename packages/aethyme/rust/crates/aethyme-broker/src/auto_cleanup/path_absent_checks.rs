//! Confirming a removed path is gone.

use super::*;

pub(super) fn ensure_auto_cleanup_path_absent(path: &Path) -> Result<(), BrokerOpError> {
    let args = format!("remove {}", path.display());
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(BrokerOpError::Git(crate::GitError::Git {
            args,
            stderr: format!(
                "Git reported worktree removal but {} still exists; retained it because its identity is unproven",
                path.display()
            ),
        })),
        Err(error) => Err(BrokerOpError::Git(crate::GitError::Git {
            args,
            stderr: format!(
                "could not verify that {} is absent after Git worktree removal; retained it: {error}",
                path.display()
            ),
        })),
    }
}
