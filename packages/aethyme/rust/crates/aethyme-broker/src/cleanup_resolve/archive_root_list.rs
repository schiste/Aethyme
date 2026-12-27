//! Every root that may hold this repository's archives.

use super::*;

impl Broker {
    /// The storage-root archive directories of this repository that exist.
    pub(crate) fn storage_recovery_archive_dirs(&self) -> Vec<PathBuf> {
        self.storage_archive_roots()
            .into_iter()
            .map(|(path, _, _)| path)
            .filter(|path| std::fs::symlink_metadata(path).is_ok())
            .collect()
    }

    /// Where the retirement lane writes new recovery archives: on the pool's
    /// volume, in a broker-owned, marked, private directory beside the
    /// checkouts (`<pool>/.aethyme-recovery-archives/<repository key>`),
    /// because the host state directory may sit on a small system volume
    /// while the pool's volume has the room. Falls back to
    /// [`Self::placed_recovery_archive_root`] when no pool is bound or the
    /// directory's marker names another repository.
    pub(crate) fn retirement_archive_root(&self) -> Result<PathBuf, BrokerOpError> {
        match self.pool_recovery_archive_root(true) {
            Some(root) => Ok(root),
            None => self.placed_recovery_archive_root(),
        }
    }

    /// The pool-side archive root (see [`Self::retirement_archive_root`]),
    /// identified by its marker and path, never by device (a remount
    /// renumbers devices). With `create`, the directory and its marker are
    /// made (private, mode 0700) when absent. `None` when no pool is bound,
    /// it does not exist, or the marker is missing (without `create`) or
    /// names another repository.
    pub(crate) fn pool_recovery_archive_root(&self, create: bool) -> Option<PathBuf> {
        let pool = self
            .require_bound_repository_worktree_root("recovery archives")
            .ok()?;
        if !std::fs::symlink_metadata(&pool)
            .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
        {
            return None;
        }
        let key = self.worktree_root_plan().ok()?.repository_key;
        let parent = pool.join(POOL_RECOVERY_ARCHIVE_DIRECTORY);
        let marker = parent.join(POOL_RECOVERY_ARCHIVE_MARKER);
        match std::fs::symlink_metadata(&parent) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => return None,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
                std::fs::create_dir(&parent).ok()?;
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).ok()?;
            }
            Err(_) => return None,
        }
        let expected = serde_json::json!({
            "schema": "aethyme.pool-recovery-archives/v1",
            "repository_key": key,
        });
        match std::fs::read(&marker) {
            Ok(bytes) => {
                let found: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
                if found.get("repository_key") != expected.get("repository_key") {
                    crate::phase_telemetry::add(
                        "recovery_archive_pool_marker_mismatch",
                        Duration::ZERO,
                    );
                    return None;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
                std::fs::write(&marker, expected.to_string()).ok()?;
            }
            Err(_) => return None,
        }
        Some(parent.join(key))
    }

    /// Every directory recovery archives of this repository may be in, the
    /// pool-side one first (when it exists), then those on storage roots
    /// (when they exist), then the host state one, so archives written
    /// before a move stay readable and restorable.
    pub(crate) fn recovery_archive_roots(&self) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        if let Some(pool) = self.pool_recovery_archive_root(false) {
            roots.push(pool);
        }
        for storage in self.storage_recovery_archive_dirs() {
            if !roots.contains(&storage) {
                roots.push(storage);
            }
        }
        if let Ok(host) = self.recovery_archive_root()
            && !roots.contains(&host)
        {
            roots.push(host);
        }
        roots
    }
}
