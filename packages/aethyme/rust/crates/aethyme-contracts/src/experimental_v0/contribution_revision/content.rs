//! What a revision changes and why.

use super::*;

impl ContributionRevision {
    pub fn base(&self) -> &SourceSnapshotId {
        &self.base
    }

    pub fn result(&self) -> &SourceSnapshotId {
        &self.result
    }

    pub fn source_changes(&self) -> &[Value] {
        &self.source_changes
    }

    pub fn brief(&self) -> Option<&BriefReference> {
        self.brief.as_ref()
    }
}
