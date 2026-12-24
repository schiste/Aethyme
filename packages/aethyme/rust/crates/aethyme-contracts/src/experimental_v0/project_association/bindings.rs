//! The descriptor records and anchors an association binds.

use super::*;

impl ProjectAssociationDescriptor {
    pub fn local_descriptor_record_id(&self) -> &RecordId {
        &self.local_descriptor_record_id
    }

    pub fn peer_descriptor_record_id(&self) -> &RecordId {
        &self.peer_descriptor_record_id
    }

    pub fn local_anchor_snapshot(&self) -> &SourceSnapshotId {
        &self.local_anchor_snapshot
    }

    pub fn peer_anchor_snapshot(&self) -> &SourceSnapshotId {
        &self.peer_anchor_snapshot
    }
}
