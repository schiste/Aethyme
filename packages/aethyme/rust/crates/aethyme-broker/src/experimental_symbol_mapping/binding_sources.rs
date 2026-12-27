//! The sources and profile of a binding.

use super::*;

impl CloneSnapshotBinding {
    pub fn right_clone_id(&self) -> &RecordId {
        &self.right_clone_id
    }

    pub fn left_source_snapshot(&self) -> &SourceSnapshotId {
        &self.left_source_snapshot
    }

    pub fn right_source_snapshot(&self) -> &SourceSnapshotId {
        &self.right_source_snapshot
    }

    pub fn profile(&self) -> &RecordId {
        &self.profile
    }
}
