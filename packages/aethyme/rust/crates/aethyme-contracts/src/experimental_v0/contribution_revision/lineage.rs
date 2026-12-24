//! What a revision belongs to and depends on.

use super::*;

impl ContributionRevision {
    pub fn project_id(&self) -> &ProjectId {
        &self.project_id
    }

    pub fn contribution_id(&self) -> &ContributionId {
        &self.contribution_id
    }

    /// Exact legacy capture lineage this revision extends. This remains a
    /// separate identity from both the logical ContributionId and revision
    /// digest, allowing the adapter to join history without rewriting old
    /// capture records.
    pub fn capture_record_id(&self) -> &RecordId {
        &self.capture_record_id
    }

    pub fn depends_on(&self) -> &[RecordId] {
        &self.depends_on
    }
}
