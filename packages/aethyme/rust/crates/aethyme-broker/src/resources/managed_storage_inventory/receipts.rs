//! Reading one root's inventory receipt.

use super::*;

#[allow(
    dead_code,
    reason = "root-set inventory receipts are consumed by the staged managed profile path"
)]
impl ManagedStorageRootInventoryReceipt {
    pub(crate) fn materialization(&self) -> &str {
        &self.materialization
    }

    pub(crate) fn filesystem_id(&self) -> &str {
        &self.filesystem_id
    }

    pub(crate) fn root_identity(&self) -> &str {
        &self.root_identity
    }

    pub(crate) fn root_instance_id(&self) -> &str {
        &self.root_instance_id
    }
}
