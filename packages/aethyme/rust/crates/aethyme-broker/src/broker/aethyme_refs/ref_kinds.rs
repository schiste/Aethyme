//! The names each kind of ref is counted under.

use super::*;

impl Kind {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Snapshot => "snapshot",
            Self::Retired => "retired",
            Self::RecoveryPrerequisite => "recovery_prerequisite",
            Self::Archive => "archive",
            Self::Tombstone => "tombstone",
        }
    }

    pub(super) fn removed_counter(self) -> &'static str {
        match self {
            Self::Snapshot => "ref_backlog_aethyme_removed_snapshot",
            Self::Retired => "ref_backlog_aethyme_removed_retired",
            Self::RecoveryPrerequisite => "ref_backlog_aethyme_removed_recovery_prerequisite",
            Self::Archive => "ref_backlog_aethyme_removed_archive",
            Self::Tombstone => "ref_backlog_aethyme_removed_tombstone",
        }
    }
}

impl Cursor {
    pub(super) fn migrating(&self) -> bool {
        self.refs_after.is_some() || self.tombstones_after > 0 || self.archives_after.is_some()
    }
}
