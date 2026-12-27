//! Keys and members of a binding.

use super::*;

impl Binding {
    pub(crate) fn key(&self) -> &RecordId {
        &self.key
    }

    /// The actual request baseline is the accepted commit. WaveSpec::baseline
    /// is the source snapshot ID and must not be substituted for this commit.
    pub(crate) fn request_baseline_commit(&self) -> &CommitOid {
        &self.accepted_commit
    }

    pub(crate) fn previous_members(&self) -> &[String] {
        match self.relation {
            RevisionRelation::Same => &self.previous.selected,
            RevisionRelation::Cross => &[],
        }
    }

    pub(crate) fn same_revision(&self) -> bool {
        self.relation == RevisionRelation::Same
    }
}
