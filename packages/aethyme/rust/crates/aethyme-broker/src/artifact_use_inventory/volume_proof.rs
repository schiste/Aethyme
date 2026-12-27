//! The volume evidence a removal needs.

use super::*;

impl Run<'_, '_> {
    /// The volume evidence for a checkout path of `key`: the primary
    /// repository's volume, and whatever the markers and the broker's records
    /// saw the checkout on.
    pub(super) fn volume_evidence(&self, key: &str, reads: &[MarkerRead]) -> VolumeEvidence {
        let mut recorded = self.world.recorded_volumes(key);
        for read in reads {
            recorded.push(RecordedVolume {
                device: read.marker.checkout_device,
                uuid: read.marker.checkout_volume_uuid,
            });
        }
        VolumeEvidence {
            primary_device: self.primary_device,
            recorded,
            trust_existing_parent: false,
        }
    }

    /// Process proofs for every marker of `key`, read with no lock held.
    pub(super) fn gather(
        &self,
        key: &str,
        parts: &KeyParts,
    ) -> HashMap<PathBuf, (ArtifactUseMarker, Evidence)> {
        let mut gathered = HashMap::new();
        if !parts.markers {
            return gathered;
        }
        if let Ok(MarkerInventory::Read(reads, _)) =
            read_markers(&self.runtime_dir.join(format!("{key}.markers")), key)
        {
            for read in reads {
                if let Some(evidence) = gather_evidence(&read.marker) {
                    gathered.insert(read.path, (read.marker, evidence));
                }
            }
        }
        gathered
    }

    pub(super) fn removed_one_file(&mut self) {
        self.report.files_removed += 1;
        self.key_removed += 1;
        if self.limits.apply {
            (self.pacing.after)(0);
        }
    }
}

impl VolumeEvidence {
    /// Whether `parent` (a directory that exists) sits on a proven-present
    /// volume.
    pub(super) fn proves(&self, parent: &Path) -> bool {
        let Ok(identity) = directory_identity(parent) else {
            return false;
        };
        if self.trust_existing_parent || identity.device == self.primary_device {
            return true;
        }
        let uuid = capture_stable_volume_uuid(parent, &identity);
        self.recorded.iter().any(|volume| {
            volume.device == identity.device
                || (uuid.is_some() && volume.uuid.is_some() && volume.uuid == uuid)
        })
    }
}
