//! Reading the totals of a root-set receipt.

use super::*;

#[allow(
    dead_code,
    reason = "root-set inventory receipts are consumed by the staged managed profile path"
)]
impl CompleteManagedStorageRootSetInventory {
    pub(crate) fn roots(&self) -> &[ManagedStorageRootInventoryReceipt] {
        &self.roots
    }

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
