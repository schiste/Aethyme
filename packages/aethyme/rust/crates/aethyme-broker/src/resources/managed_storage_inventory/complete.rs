//! The complete inventory of one root.

use super::*;

#[derive(Debug)]
pub(super) struct CompleteManagedStorageInventory {
    pub(super) repository: String,
    pub(super) filesystem_id: String,
    pub(super) claim_id: String,
    pub(super) request_digest: String,
    pub(super) root_identity: String,
    pub(super) lease_id: String,
    pub(super) generation: u64,
    pub(super) allocated_bytes: u64,
    pub(super) root_instance_id: Option<String>,
    pub(super) entry_count: usize,
    pub(super) inventory_digest: String,
    pub(super) root_present: bool,
}

impl CompleteManagedStorageInventory {
    pub(super) fn validate_for(
        &self,
        request: &ManagedStorageClaimRequest,
        grant: &HostResourceGrant,
    ) -> Result<(), HostResourceError> {
        let request_digest = super::super::managed_storage_claim_digest(request)?;
        if self.repository != request.repository
            || self.filesystem_id != request.filesystem_id
            || self.claim_id != request.claim_id
            || self.request_digest != request_digest
            || self.root_identity != request.root_identity
            || self.lease_id != grant.lease.lease_id
            || self.generation != grant.lease.generation
            || self.inventory_digest.is_empty()
            || self.entry_count == 0
            || self.root_present != self.root_instance_id.is_some()
        {
            return Err(managed_storage_refusal(
                "managed_storage_inventory_mismatch",
                "complete inventory receipt does not match this claim and exact owner generation",
            ));
        }
        Ok(())
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn scan_complete(
    root: &RootBinding,
    grant: &HostResourceGrant,
    request: &ManagedStorageClaimRequest,
) -> Result<CompleteManagedStorageInventory, HostResourceError> {
    let mut scan = InventoryScan::begin(root, ScanLimits::existing_owner())?;
    let tree = loop {
        match scan.poll(512)? {
            InventoryScanPoll::Pending => {}
            InventoryScanPoll::Complete(tree) => break tree,
        }
    };
    Ok(CompleteManagedStorageInventory {
        repository: request.repository.clone(),
        filesystem_id: root.filesystem_id().to_owned(),
        claim_id: request.claim_id.clone(),
        request_digest: super::super::managed_storage_claim_digest(request)?,
        root_identity: root.root_identity().to_owned(),
        lease_id: grant.lease.lease_id.clone(),
        generation: grant.lease.generation,
        allocated_bytes: tree.allocated_bytes(),
        root_instance_id: tree.root_instance_id().map(str::to_owned),
        entry_count: tree.entry_count(),
        inventory_digest: tree.inventory_digest().to_owned(),
        root_present: tree.root_present(),
    })
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn scan_complete(
    _root: &RootBinding,
    _grant: &HostResourceGrant,
    _request: &ManagedStorageClaimRequest,
) -> Result<CompleteManagedStorageInventory, HostResourceError> {
    Err(managed_storage_refusal(
        "managed_storage_inventory_unsupported",
        "bounded managed-storage inventory is currently supported only on macOS and Linux",
    ))
}
