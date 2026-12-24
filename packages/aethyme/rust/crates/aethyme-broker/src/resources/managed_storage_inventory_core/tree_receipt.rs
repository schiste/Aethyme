//! The digest and presence of a tree inventory.

use super::*;

impl TreeInventory {
    pub(in crate::resources) fn inventory_digest(&self) -> &str {
        &self.inventory_digest
    }

    pub(in crate::resources) fn root_present(&self) -> bool {
        self.root_present
    }
}
