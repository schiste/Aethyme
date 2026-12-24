//! What a transition starts from.

use super::*;

impl FileIdentityTransition {
    pub fn project_id(&self) -> &ProjectId {
        &self.project_id
    }

    pub fn proposal_id(&self) -> &str {
        &self.proposal_id
    }

    pub fn base(&self) -> &SourceSnapshotId {
        &self.base
    }

    pub fn result(&self) -> &SourceSnapshotId {
        &self.result
    }
}
