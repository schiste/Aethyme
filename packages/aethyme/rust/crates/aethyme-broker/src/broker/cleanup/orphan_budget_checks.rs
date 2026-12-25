//! The bounds and deadline of one orphan residue scan.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl OrphanResidueBudget {
    pub(super) fn new(deadline: std::time::Instant) -> Self {
        Self::with_limits(
            deadline,
            MAX_ORPHAN_RESIDUE_ENUMERATED_ENTRIES,
            MAX_ORPHAN_RESIDUE_ENUMERATED_NAME_BYTES,
            MAX_ORPHAN_RESIDUE_SNAPSHOT_PATH_BYTES,
        )
    }

    pub(super) fn with_limits(
        deadline: std::time::Instant,
        max_enumerated_entries: usize,
        max_enumerated_name_bytes: usize,
        max_snapshot_path_bytes: usize,
    ) -> Self {
        Self {
            deadline,
            enumerated_entries: 0,
            enumerated_name_bytes: 0,
            traversal_entries: 0,
            snapshot_path_bytes: 0,
            max_enumerated_entries,
            max_enumerated_name_bytes,
            max_snapshot_path_bytes,
        }
    }

    pub(super) fn check_deadline(&self) -> Result<(), String> {
        if std::time::Instant::now() >= self.deadline {
            Err("orphan residue processing exceeded its time budget".into())
        } else {
            Ok(())
        }
    }

    pub(super) fn begin_inventory(&mut self) {
        self.traversal_entries = 0;
        self.snapshot_path_bytes = 0;
    }
}
