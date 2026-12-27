//! The root-set scan where it is unsupported.

use super::*;

#[allow(
    dead_code,
    reason = "managed preparation consumer remains disabled until its ownership fences are qualified"
)]
impl<'a> ManagedStorageOwner<'a> {
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub(crate) fn begin_root_set_inventory_scan<'b>(
        &mut self,
        _binding: &'b ManagedStorageRootSetBinding,
    ) -> Result<ManagedStorageRootSetInventoryScan<'b>, HostResourceError> {
        Err(managed_storage_refusal(
            "managed_storage_inventory_unsupported",
            "bounded managed-storage inventory is currently supported only on macOS and Linux",
        ))
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub(crate) fn poll_root_set_inventory_scan(
        &mut self,
        _scan: &mut ManagedStorageRootSetInventoryScan<'_>,
        _work_budget: usize,
    ) -> Result<ManagedStorageRootSetInventoryPoll, HostResourceError> {
        Err(managed_storage_refusal(
            "managed_storage_inventory_unsupported",
            "bounded managed-storage inventory is currently supported only on macOS and Linux",
        ))
    }

    pub(super) fn consume_inventory(
        &mut self,
        request: &ManagedStorageClaimRequest,
        inventory: CompleteManagedStorageInventory,
    ) -> Result<ManagedStorageClaim, HostResourceError> {
        self.validate_request(request)?;
        inventory.validate_for(request, &self.grant)?;
        self.coordinator.reconcile_managed_storage_claim(
            request,
            inventory.allocated_bytes,
            inventory.root_instance_id.as_deref(),
            inventory.root_present,
        )
    }
}
