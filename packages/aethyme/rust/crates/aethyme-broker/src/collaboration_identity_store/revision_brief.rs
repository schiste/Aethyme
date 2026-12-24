//! The brief and capture lineage of a resolved revision.

use super::*;

impl ResolvedContributionRevision {
    /// The exact validated immutable rationale attached to this revision.
    pub fn brief(&self) -> Option<&Brief> {
        self.brief.as_ref()
    }

    /// Exact canonical bytes of the brief object validated against this revision.
    pub fn brief_record_bytes(&self) -> Option<&[u8]> {
        self.brief_record_bytes.as_deref()
    }

    pub fn capture_record_id(&self) -> &RecordId {
        &self.capture_record_id
    }

    pub fn capture_lineage(&self) -> &RecordId {
        &self.capture_record_id
    }
}
