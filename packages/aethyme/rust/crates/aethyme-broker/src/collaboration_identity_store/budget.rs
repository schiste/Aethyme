//! The bounds of one identity replay.

use super::*;

#[derive(Debug)]
pub(super) struct ReplayBudget {
    pub(super) archive_bytes_remaining: usize,
    pub(super) identity_entry_units_remaining: usize,
}

impl ReplayBudget {
    pub(super) fn new() -> Self {
        Self {
            archive_bytes_remaining: MAX_REPLAY_ARCHIVE_BYTES,
            identity_entry_units_remaining: MAX_REPLAY_IDENTITY_ENTRY_UNITS,
        }
    }

    pub(super) fn admit_transition(
        &mut self,
        base_entries: usize,
        result_entries: usize,
    ) -> Result<(), IdentityStoreError> {
        // Advancing clones the complete identity map into the transition and
        // replay result state. Charge four map-entry copies before that work.
        let units = base_entries
            .saturating_add(result_entries)
            .saturating_mul(4);
        if units > self.identity_entry_units_remaining {
            return Err(IdentityStoreError::ReplayByteLimit);
        }
        self.identity_entry_units_remaining -= units;
        Ok(())
    }
}

// These accessors are consumed only by the reserved experimental resolver.
#[allow(dead_code)]
impl PersistedProjectAssociation {
    pub(crate) fn descriptor(&self) -> &ProjectAssociationDescriptor {
        &self.descriptor
    }

    pub(crate) fn is_confirmed(&self) -> bool {
        self.confirmed
    }
}
