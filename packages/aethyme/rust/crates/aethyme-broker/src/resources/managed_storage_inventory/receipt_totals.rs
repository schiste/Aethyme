//! Reading the totals of a root's receipt.

use super::*;

#[allow(
    dead_code,
    reason = "root-set inventory receipts are consumed by the staged managed profile path"
)]
impl ManagedStorageRootInventoryReceipt {
    pub(crate) fn allocated_bytes(&self) -> u64 {
        self.allocated_bytes
    }

    pub(crate) fn entry_count(&self) -> usize {
        self.entry_count
    }

    pub(crate) fn inventory_digest(&self) -> &str {
        &self.inventory_digest
    }
}
