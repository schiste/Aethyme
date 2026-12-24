//! Reading the identity of a root-set receipt.

use super::*;

#[allow(
    dead_code,
    reason = "root-set inventory receipts are consumed by the staged managed profile path"
)]
impl CompleteManagedStorageRootSetInventory {
    pub(crate) fn repository(&self) -> &str {
        &self.repository
    }

    pub(crate) fn root_set_digest(&self) -> &str {
        &self.root_set_digest
    }

    pub(crate) fn lease_id(&self) -> &str {
        &self.lease_id
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }
}
