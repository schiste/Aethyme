//! Provenance and ownership of a resolved state.

use super::*;

impl ResolvedProjectFileIdentityState {
    pub fn provenance(&self) -> &IdentityStateProvenance {
        &self.provenance
    }

    pub(super) fn belongs_to(&self, binding: &ApprovedProjectBinding) -> bool {
        self.store_project == binding.store_project
            && self.store_dir == binding.store_dir
            && self.descriptor_record_id == binding.descriptor_record_id
            && self.snapshot == *self.state.snapshot()
            && self.state.project_id() == &binding.project_id
    }
}

impl ResolvedContributionRevision {
    pub fn revision(&self) -> &ContributionRevision {
        &self.revision
    }

    pub fn record_id(&self) -> &RecordId {
        &self.record_id
    }
}
