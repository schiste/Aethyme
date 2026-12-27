//! The snapshot reference and its accessors.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotRef {
    pub id: RecordId,
    pub object: ObjectDigest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionSnapshot {
    pub(super) reference: SnapshotRef,
    pub(super) target_revision: RecordId,
    pub(super) spec: ExecutionSpec,
}

impl ExecutionSnapshot {
    pub fn id(&self) -> &RecordId {
        &self.reference.id
    }

    pub fn reference(&self) -> &SnapshotRef {
        &self.reference
    }

    pub fn target_revision(&self) -> &RecordId {
        &self.target_revision
    }

    pub fn spec(&self) -> &ExecutionSpec {
        &self.spec
    }
}
