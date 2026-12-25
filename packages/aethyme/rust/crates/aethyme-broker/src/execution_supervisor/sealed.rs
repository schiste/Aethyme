//! The sealed artifact and its accessors.

use super::*;

/// Not deserializable or cloneable. Only a successfully observed, stopped build
/// can construct this capability; an artifact descriptor alone cannot do so.
#[derive(Debug)]
pub struct SealedArtifact {
    pub(crate) id: RecordId,
    pub(crate) record: ObjectDigest,
    pub(crate) output: artifact::Output,
    pub(crate) execution: RecordId,
    pub(crate) generation: String,
    pub(crate) runtime: String,
    pub(crate) epoch: crate::local_authority::Epoch,
}

impl SealedArtifact {
    pub fn id(&self) -> &RecordId {
        &self.id
    }

    pub fn output_id(&self) -> aethyme_contracts::experimental_v0::SourceSnapshotId {
        self.output.manifest.id()
    }

    pub fn execution(&self) -> &RecordId {
        &self.execution
    }

    pub fn record_object(&self) -> ObjectDigest {
        self.record
    }
}
