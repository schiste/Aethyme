//! Revalidating the primary root a build folder user holds.

use super::*;

impl ArtifactUsePrimaryRootWitnessGuard {
    pub(crate) fn witness(&self) -> &ArtifactUsePrimaryRootWitness {
        &self.witness
    }

    /// Re-read the exact registry rows and owner-marker bytes while retaining
    /// the same exclusive registry lock.
    pub(crate) fn revalidate(&self) -> io::Result<()> {
        let current = build_artifact_use_primary_root_witness(
            &self.host_database,
            &self.witness.primary_root,
            &self.witness.repository_key,
        )?;
        if current != self.witness {
            return Err(invalid(
                "primary-root registry witness changed during artifact-use reconciliation",
            ));
        }
        Ok(())
    }

    /// Accept the live primary identity or an exact mount-scoped primary
    /// identity saved by a validated registration for this same repository.
    /// The inode must match in both cases; an old device is accepted only
    /// through the stable identity rules of the retained origin record.
    pub(crate) fn matches_marker_identity(
        &self,
        primary_root: &Path,
        device: u64,
        inode: u64,
    ) -> bool {
        self.witness
            .matches_marker_identity(primary_root, device, inode)
    }
}

impl ArtifactUsePrimaryRootWitness {
    pub(super) fn matches_marker_identity(
        &self,
        primary_root: &Path,
        device: u64,
        inode: u64,
    ) -> bool {
        if primary_root != self.primary_root || inode != self.current_identity.inode {
            return false;
        }
        if device == self.current_identity.device {
            return true;
        }
        self.rows.iter().any(|row| {
            row.origin_identity.device == device
                && row.origin_identity.inode == inode
                && row
                    .origin_identity
                    .same_registered_object(&self.current_identity)
        })
    }
}
