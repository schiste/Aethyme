//! Accessors of a resolved revision.

use super::*;

impl ResolvedContributionRevision {
    /// The local capture operation that minted this logical ContributionId;
    /// absent only for a byte-validated received packet not yet indexed here.
    pub fn capture_operation_id(&self) -> Option<&str> {
        self.operation_id.as_deref()
    }

    pub fn object_digest(&self) -> ObjectDigest {
        self.object_digest
    }

    pub fn brief_object_digest(&self) -> Option<ObjectDigest> {
        self.brief_object_digest
    }

    pub fn brief_digest(&self) -> Option<ObjectDigest> {
        self.brief_object_digest
    }
}
