//! What a descriptor names.

use super::*;

impl ProjectDescriptor {
    pub fn project_id(&self) -> &ProjectId {
        &self.project_id
    }

    pub fn anchor_commit(&self) -> &str {
        &self.anchor_commit
    }

    pub fn anchor_snapshot(&self) -> &SourceSnapshotId {
        &self.anchor_snapshot
    }

    pub fn files(&self) -> &[EnrolledFile] {
        &self.files
    }
}
