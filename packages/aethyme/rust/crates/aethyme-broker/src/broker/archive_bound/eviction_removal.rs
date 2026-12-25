//! Removing one archive whose work has landed.

use super::*;

impl Broker {
    /// Remove one fully landed archive, re-proving ownership and landing
    /// under the lifecycle claim (a reuse restoring from it waits for the
    /// claim, then finds it gone and recreates from the branch, which holds
    /// everything the archive did). The manifest goes last.
    pub(in super::super) fn evict_landed_archive(
        &self,
        archive: &crate::cleanup_resolve::OwnedRecoveryArchive,
        deadline: Instant,
    ) -> Result<(), String> {
        let Some(_claim) = self
            .try_claim_worktree_lifecycle("retire")
            .map_err(|error| error.to_string())?
        else {
            return Err("another checkout lifecycle operation is running".into());
        };
        if crate::storage_ledger::keep_marker(&archive.path).exists() {
            return Err("kept by the owner's marker".into());
        }
        // The full proof, for this one archive only, bounded by the pass.
        crate::phase_telemetry::add("recovery_archive_bound_verified", Duration::ZERO);
        let current = self.owned_recovery_archive_with(
            &archive.path,
            &self.inspected_recovery_archive_roots(),
            crate::cleanup_resolve::ArchiveProof::Full {
                deadline: Some(deadline),
            },
        )?;
        if current.session_id != archive.session_id
            || current.head != archive.head
            || !self.recovery_archive_landed(&current)
        {
            return Err("no longer a fully landed archive".into());
        }
        // Once proven, the removal gets a short grace past the pass budget:
        // stopping it half way would leave an archive that no longer proves.
        match crate::gc::remove_condemned_tree(
            &current.path,
            Some(crate::cleanup_resolve::MANIFEST_FILE),
            Some(deadline.max(Instant::now() + ARCHIVE_REMOVAL_GRACE)),
        ) {
            Ok(crate::gc::TreeRemoval::Complete) => {}
            Ok(crate::gc::TreeRemoval::Interrupted) => {
                return Err("removal interrupted at the deadline".into());
            }
            Err(error) => return Err(error.to_string()),
        }
        if std::fs::symlink_metadata(&current.path).is_ok() {
            return Err("archive removal could not be verified".into());
        }
        self.release_recovery_archive_prerequisite_refs_after_removal(&current)
    }
}
