//! Where this repository places recovery archives.

use super::*;

impl Broker {
    /// Where recovery archives for this repository live: host state, beside
    /// the worktrees, so an archive outlives both the worktree and a deleted
    /// clone. A repository under the system temp directory (a test fixture or
    /// scratch clone) keeps them in its own `.aethyme/` instead, by the same
    /// rule that keeps its worktrees out of durable host state.
    pub(crate) fn recovery_archive_root(&self) -> Result<PathBuf, BrokerOpError> {
        let key = self.worktree_root_plan()?.repository_key;
        Ok(match self.durable_archive_state_dir() {
            Some(base) => base.join(RECOVERY_ARCHIVE_DIRECTORY).join(key),
            None => self
                .main_root()
                .join(".aethyme")
                .join(RECOVERY_ARCHIVE_DIRECTORY),
        })
    }

    /// The host state directory [`Self::recovery_archive_root`] sits in, when
    /// it is not the repository's own `.aethyme/`.
    pub(super) fn durable_archive_state_dir(&self) -> Option<&PathBuf> {
        let storage = self.storage_context();
        storage.host_state_dir.as_ref().filter(|_| {
            storage.host_state_dir_is_explicit
                || !crate::host_state::path_is_ephemeral(self.main_root())
        })
    }

    /// Where a new recovery archive goes when no pool takes it: on the
    /// adopted storage root `storage.toml` `[placement] recovery_archives =
    /// "storage"` names (`<root>/recovery-archives/<repository key>`), when
    /// it qualifies; else [`Self::recovery_archive_root`]. A missing or
    /// unqualified root falls back to host state (counted by reason), never
    /// fails the write.
    pub(crate) fn placed_recovery_archive_root(&self) -> Result<PathBuf, BrokerOpError> {
        use crate::storage_ledger::placement;
        if let Some(host_state) = self.durable_archive_state_dir()
            && let Some(root) =
                placement::resolve(host_state, placement::Data::RecoveryArchives).storage_root
        {
            let key = self.worktree_root_plan()?.repository_key;
            // Every writer that gets this path (the operation archive lane
            // included) may write there next: readers must know of the root
            // first, or an unmounted root would read as holding nothing.
            // Unrecordable, the archive stays in host state.
            match placement::record_archive_storage_root(host_state, &root) {
                Ok(()) => return Ok(root.join(RECOVERY_ARCHIVE_DIRECTORY).join(key)),
                Err(error) => {
                    crate::phase_telemetry::add(
                        "storage_placement_fallback_unrecorded",
                        Duration::ZERO,
                    );
                    crate::warn_unrecorded::<(), _>(
                        "record the archive storage root (archives stay in host state)",
                        Err(error),
                    );
                }
            }
        }
        self.recovery_archive_root()
    }

    /// This repository's archive directory on each storage root that may
    /// hold archives (see [`crate::storage_ledger::placement`]): `(archive
    /// directory, storage root, recorded as having received archives)`.
    /// Empty when archives stay in the repository's own `.aethyme/`.
    pub(super) fn storage_archive_roots(&self) -> Vec<(PathBuf, PathBuf, bool)> {
        let Some(host_state) = self.durable_archive_state_dir() else {
            return Vec::new();
        };
        let roots = crate::storage_ledger::placement::archive_storage_roots(host_state);
        if roots.is_empty() {
            return Vec::new();
        }
        let Ok(key) = self.worktree_root_plan().map(|plan| plan.repository_key) else {
            return Vec::new();
        };
        roots
            .into_iter()
            .map(|(root, recorded)| {
                (
                    root.join(RECOVERY_ARCHIVE_DIRECTORY).join(&key),
                    root,
                    recorded,
                )
            })
            .collect()
    }
}
