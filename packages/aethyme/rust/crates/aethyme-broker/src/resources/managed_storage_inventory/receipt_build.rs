//! Polling a scan and building its receipt.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[allow(
    dead_code,
    reason = "root-set inventory polling is consumed by the staged managed profile path"
)]
impl ManagedStorageRootSetInventoryScan<'_> {
    pub(super) fn poll_next(
        &mut self,
        work_budget: usize,
    ) -> Result<ManagedStorageRootSetInventoryPoll, HostResourceError> {
        let root = self
            .binding
            .roots
            .get(self.next_root)
            .ok_or_else(|| scan_refusal("managed root-set scan has no remaining root"))?;
        if self.current.is_none() {
            self.current = Some(InventoryScan::begin(root, ScanLimits::existing_owner())?);
        }

        let tree = match self
            .current
            .as_mut()
            .ok_or_else(|| scan_refusal("managed root-set scan lost its active root"))?
            .poll(work_budget)?
        {
            InventoryScanPoll::Pending => return Ok(ManagedStorageRootSetInventoryPoll::Pending),
            InventoryScanPoll::Complete(tree) => tree,
        };
        if !tree.root_present() {
            return Err(managed_storage_refusal(
                "managed_storage_root_set_incomplete",
                "every selected managed root must exist before a complete root-set inventory is issued",
            ));
        }
        let root_instance_id = tree.root_instance_id().ok_or_else(|| {
            managed_storage_refusal(
                "managed_storage_root_instance_missing",
                "a present managed root must have a pinned instance identity",
            )
        })?;
        validate_unique_root_instance(&self.receipts, root_instance_id)?;
        self.receipts.push(ManagedStorageRootInventoryReceipt {
            materialization: root.materialization().to_owned(),
            filesystem_id: root.filesystem_id().to_owned(),
            root_identity: root.root_identity().to_owned(),
            root_instance_id: root_instance_id.to_owned(),
            allocated_bytes: tree.allocated_bytes(),
            entry_count: tree.entry_count(),
            inventory_digest: tree.inventory_digest().to_owned(),
        });
        self.current = None;
        self.next_root += 1;
        if self.next_root < self.binding.roots.len() {
            return Ok(ManagedStorageRootSetInventoryPoll::Pending);
        }

        self.finished = true;
        self.build_complete_receipt()
            .map(ManagedStorageRootSetInventoryPoll::Complete)
    }

    fn build_complete_receipt(
        &self,
    ) -> Result<CompleteManagedStorageRootSetInventory, HostResourceError> {
        if self.receipts.len() != self.binding.roots.len() {
            return Err(scan_refusal(
                "managed root-set scan completed with an incomplete receipt",
            ));
        }
        let mut allocated_bytes = 0_u64;
        let mut entry_count = 0_usize;
        let mut inventory_digest = Sha256::new();
        inventory_digest.update(b"aethyme-managed-storage-root-set-inventory-v1\0");
        update_root_set_hash_component(&mut inventory_digest, self.binding.repository.as_bytes());
        update_root_set_hash_component(&mut inventory_digest, self.binding.digest.as_bytes());
        update_root_set_hash_component(&mut inventory_digest, self.lease_id.as_bytes());
        inventory_digest.update(self.generation.to_le_bytes());
        inventory_digest.update((self.receipts.len() as u64).to_le_bytes());
        for receipt in &self.receipts {
            allocated_bytes = allocated_bytes
                .checked_add(receipt.allocated_bytes)
                .ok_or_else(|| {
                    managed_storage_refusal(
                        "managed_storage_inventory_overflow",
                        "aggregate root-set allocated bytes exceeded the supported range",
                    )
                })?;
            entry_count = entry_count
                .checked_add(receipt.entry_count)
                .ok_or_else(|| {
                    managed_storage_refusal(
                        "managed_storage_inventory_overflow",
                        "aggregate root-set entry count exceeded the supported range",
                    )
                })?;
            update_root_set_hash_component(
                &mut inventory_digest,
                receipt.materialization.as_bytes(),
            );
            update_root_set_hash_component(&mut inventory_digest, receipt.filesystem_id.as_bytes());
            update_root_set_hash_component(&mut inventory_digest, receipt.root_identity.as_bytes());
            update_root_set_hash_component(
                &mut inventory_digest,
                receipt.root_instance_id.as_bytes(),
            );
            inventory_digest.update(receipt.allocated_bytes.to_le_bytes());
            inventory_digest.update((receipt.entry_count as u64).to_le_bytes());
            update_root_set_hash_component(
                &mut inventory_digest,
                receipt.inventory_digest.as_bytes(),
            );
        }
        Ok(CompleteManagedStorageRootSetInventory {
            repository: self.binding.repository.clone(),
            root_set_digest: self.binding.digest.clone(),
            lease_id: self.lease_id.clone(),
            generation: self.generation,
            roots: self.receipts.clone(),
            allocated_bytes,
            entry_count,
            inventory_digest: format!("{:x}", inventory_digest.finalize()),
        })
    }
}
