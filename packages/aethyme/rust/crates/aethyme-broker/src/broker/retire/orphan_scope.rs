//! The guard held while an orphaned checkout is moved into the trash.

use super::*;

/// Holds [`ORPHAN_REMOVAL`] for the removal of one orphaned checkout.
pub(in super::super) struct OrphanRemovalScope(pub(super) bool);

impl OrphanRemovalScope {
    pub(in super::super) fn enter() -> Self {
        Self(ORPHAN_REMOVAL.with(|cell| cell.replace(true)))
    }
}

impl Drop for OrphanRemovalScope {
    fn drop(&mut self) {
        ORPHAN_REMOVAL.with(|cell| cell.set(self.0));
    }
}
