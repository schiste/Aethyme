//! The identifiers a binding names.

use super::*;

impl CloneSnapshotBinding {
    pub fn association_record_id(&self) -> &RecordId {
        &self.association_record_id
    }

    pub fn left_project_id(&self) -> &ProjectId {
        &self.left_project_id
    }

    pub fn right_project_id(&self) -> &ProjectId {
        &self.right_project_id
    }

    pub fn left_clone_id(&self) -> &RecordId {
        &self.left_clone_id
    }
}
