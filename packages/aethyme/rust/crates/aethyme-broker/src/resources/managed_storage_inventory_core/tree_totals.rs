//! The totals of a tree inventory.

use super::*;

impl TreeInventory {
    pub(in crate::resources) fn allocated_bytes(&self) -> u64 {
        self.allocated_bytes
    }

    pub(in crate::resources) fn root_instance_id(&self) -> Option<&str> {
        self.root_instance_id.as_deref()
    }

    pub(in crate::resources) fn entry_count(&self) -> usize {
        self.entry_count
    }
}
