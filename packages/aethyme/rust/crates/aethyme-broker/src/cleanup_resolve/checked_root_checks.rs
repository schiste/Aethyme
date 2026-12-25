//! Which archive roots pass their checks.

use super::*;

impl Broker {
    /// [`Self::recovery_archive_roots`] for a decision that deletes when it
    /// finds no archive: `None` when a root an archive may be in cannot be
    /// resolved (the pool's binding cannot be verified, its volume is not
    /// there, its archive directory or marker cannot be read, or host state
    /// is not there). A repository with no pool bound has only the host root,
    /// and a pool with no archive directory yet adds none. A marker naming
    /// another repository forbids writing, not looking: this repository's own
    /// directory beside it is included.
    pub(crate) fn checked_recovery_archive_roots(&self) -> Option<Vec<CheckedArchiveRoot>> {
        use crate::store::repository_binding::RepositoryWorktreeBindingState as State;
        let mut roots = Vec::new();
        match self.store_ref().repository_worktree_binding().ok()?.state {
            State::FreshUnbound | State::LegacyUnbound => {}
            State::FreshReserved | State::RecoveryRequired => return None,
            State::Bound => {
                let pool = self.validate_bound_repository_worktree_root().ok()??;
                let parent = pool.join(POOL_RECOVERY_ARCHIVE_DIRECTORY);
                match std::fs::symlink_metadata(&parent) {
                    Ok(metadata) if metadata.is_dir() => {
                        let marker =
                            std::fs::read(parent.join(POOL_RECOVERY_ARCHIVE_MARKER)).ok()?;
                        let marker: serde_json::Value = serde_json::from_slice(&marker).ok()?;
                        marker.get("repository_key")?.as_str()?;
                        roots.push(CheckedArchiveRoot {
                            path: parent.join(self.worktree_root_plan().ok()?.repository_key),
                            anchor: parent,
                        });
                    }
                    Ok(_) => return None,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return None,
                }
            }
        }
        // A storage root that received archives and cannot be reached now
        // (unmounted) may hold some: nothing can be judged absent.
        for (path, anchor, recorded) in self.storage_archive_roots() {
            let reachable = std::fs::symlink_metadata(&anchor)
                .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
                && crate::verification::removable_volume_unavailable_reason(&anchor).is_none();
            if reachable {
                if !roots.iter().any(|root| root.path == path) {
                    roots.push(CheckedArchiveRoot { path, anchor });
                }
            } else if recorded {
                crate::phase_telemetry::add(
                    "recovery_archive_storage_root_unreachable",
                    Duration::ZERO,
                );
                return None;
            }
        }
        let anchor = match self.durable_archive_state_dir() {
            Some(base) => host_state_anchor(base)?,
            None => self.main_root(),
        };
        let path = self.recovery_archive_root().ok()?;
        if !roots.iter().any(|root| root.path == path) {
            roots.push(CheckedArchiveRoot {
                path,
                anchor: anchor.to_path_buf(),
            });
        }
        Some(roots)
    }
}
