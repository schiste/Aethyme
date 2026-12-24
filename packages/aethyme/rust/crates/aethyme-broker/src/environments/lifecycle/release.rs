//! Releasing leases and removing the exported source.

use super::{Lifecycle, LifecycleError, RESERVATION_GRANT, export_commit, read_grant};
use crate::environments::store::EnvironmentRecord;
use crate::resources::HostResourceError;
use std::path::{Path, PathBuf};

impl Lifecycle {
    pub(super) fn release_all(&mut self, env_id: &str) -> Result<(), LifecycleError> {
        self.release_capacity(env_id)?;
        if let Some(grant) = read_grant(&self.root, env_id, RESERVATION_GRANT) {
            match self.coordinator.release(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            ) {
                Ok(_) | Err(HostResourceError::LeaseNotFound(_)) => {}
                Err(error) => return Err(error.into()),
            }
        }
        self.store.set_leases(env_id, None, None)?;
        Ok(())
    }

    /// Where destroy hooks run: the worktree if it still exists, else a
    /// temporary export of the recorded commit. The second value keeps the
    /// export alive until destroy finishes.
    pub(super) fn destroy_source(
        &self,
        record: &EnvironmentRecord,
    ) -> Result<(PathBuf, Option<tempfile::TempDir>), String> {
        // A shared environment runs from an Aethyme-made export, which has no
        // Git metadata; its marker proves it is the export of the recorded
        // commit (#1217).
        if let (Some(root), Some(commit)) = (&record.worktree_root, &record.snapshot.source.commit)
            && matches!(
                record.owner,
                super::super::compile::EnvironmentOwner::Ref { .. }
            )
            && super::super::shared::is_shared_export_of(&self.root, Path::new(root), commit)
        {
            return Ok((PathBuf::from(root), None));
        }
        if let Some(root) = &record.worktree_root
            && Path::new(root).is_dir()
            && !matches!(
                record.owner,
                super::super::compile::EnvironmentOwner::Ref { .. }
            )
        {
            // A path can be reused after manual checkout removal. Never run
            // recorded hooks in a replacement repository at the same name.
            if let Some(main_root) = &record.main_root {
                let expected = crate::git::GitRepo::worktree_common_dir(Path::new(main_root))
                    .map_err(|error| format!("cannot verify recorded repository: {error}"))?
                    .canonicalize()
                    .map_err(|error| format!("cannot resolve recorded repository: {error}"))?;
                let actual = crate::git::GitRepo::worktree_common_dir(Path::new(root))
                    .map_err(|error| format!("cannot verify current worktree: {error}"))?
                    .canonicalize()
                    .map_err(|error| format!("cannot resolve current worktree: {error}"))?;
                if actual != expected {
                    return Err("worktree path now belongs to a different repository".into());
                }
            }
            return Ok((PathBuf::from(root), None));
        }
        let needs_files = record
            .snapshot
            .components
            .iter()
            .any(|c| c.commands.destroy.is_some() || c.commands.stop.is_some());
        let export = tempfile::tempdir().map_err(|e| e.to_string())?;
        if !needs_files {
            return Ok((export.path().to_path_buf(), Some(export)));
        }
        let commit = record
            .snapshot
            .source
            .commit
            .as_deref()
            .ok_or("the snapshot records no commit")?;
        let main_root = record
            .main_root
            .as_deref()
            .ok_or("the environment records no repository root")?;
        export_commit(Path::new(main_root), commit, export.path())?;
        Ok((export.path().to_path_buf(), Some(export)))
    }
}
