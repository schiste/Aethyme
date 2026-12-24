//! Anchors of an approved project binding.

use super::*;

impl ApprovedProjectBinding {
    pub fn anchor_commit(&self) -> &CommitOid {
        &self.anchor_commit
    }

    pub fn committed_config_commit(&self) -> &CommitOid {
        &self.committed_config_commit
    }

    pub fn bootstrap_snapshot(&self) -> &SourceSnapshotId {
        &self.bootstrap_snapshot
    }

    pub fn bootstrap_transition_sha256(&self) -> &str {
        &self.bootstrap_transition_sha256
    }
}
