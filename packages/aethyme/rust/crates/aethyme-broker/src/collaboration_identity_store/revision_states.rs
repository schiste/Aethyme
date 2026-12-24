//! The states of a resolved revision.

use super::*;

impl ResolvedContributionRevision {
    pub fn base_state(&self) -> &ResolvedProjectFileIdentityState {
        &self.base_state
    }

    pub fn result_state(&self) -> &ResolvedProjectFileIdentityState {
        &self.result_state
    }

    /// The opaque transition recomputed from this approved binding and the
    /// exact retained base/result snapshots. It can be passed directly to
    /// validate_file_proposals without rebuilding a caller-controlled map.
    pub fn identity_transition(&self) -> &FileIdentityTransition {
        &self.identity_transition
    }

    /// Exact revision ancestors, including this revision, whose immutable
    /// FileId transitions support the resolved result.
    pub fn identity_proof_revision_ids(&self) -> &BTreeSet<RecordId> {
        &self.identity_proof_revision_ids
    }
}
