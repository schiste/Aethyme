//! Accessors of a resolved identity state.

use super::*;

impl ApprovedProjectBinding {
    pub(super) fn belongs_to(&self, store: &CollaborationStore) -> bool {
        self.store_project == *store.project() && self.store_dir == store.project_dir()
    }
}

impl ResolvedProjectFileIdentityState {
    pub fn snapshot_id(&self) -> &SourceSnapshotId {
        &self.snapshot
    }

    pub fn descriptor_record_id(&self) -> &RecordId {
        &self.descriptor_record_id
    }

    pub fn state(&self) -> &ProjectFileIdentityState {
        &self.state
    }
}
