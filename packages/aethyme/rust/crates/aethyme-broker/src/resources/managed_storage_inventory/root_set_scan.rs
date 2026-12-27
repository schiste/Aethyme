//! The bounded scan of a set of roots.

use super::*;

#[allow(
    dead_code,
    reason = "managed preparation consumer remains disabled until its ownership fences are qualified"
)]
impl<'a> ManagedStorageOwner<'a> {
    /// Start a bounded scan of sibling materializations under this exact
    /// repository preparation-cache lease. Roots are observed sequentially;
    /// the lease coordinates broker writers for this cache, not unrelated
    /// filesystem writers. The set binding must come from the same cache root
    /// and repository as this owner.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn begin_root_set_inventory_scan<'b>(
        &mut self,
        binding: &'b ManagedStorageRootSetBinding,
    ) -> Result<ManagedStorageRootSetInventoryScan<'b>, HostResourceError> {
        self.validate_root_set_binding(binding)?;
        self.renew()?;
        Ok(ManagedStorageRootSetInventoryScan {
            binding,
            lease_id: self.grant.lease.lease_id.clone(),
            generation: self.grant.lease.generation,
            next_root: 0,
            current: None,
            receipts: Vec::with_capacity(binding.roots.len()),
            failed: false,
            finished: false,
        })
    }

    /// Advance at most one scanner poll, renewing this same lease before and
    /// after the bounded work. Roots are scanned one at a time, so completion
    /// does not imply an atomic snapshot across the set. A failed or completed
    /// scan is terminal.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn poll_root_set_inventory_scan(
        &mut self,
        scan: &mut ManagedStorageRootSetInventoryScan<'_>,
        work_budget: usize,
    ) -> Result<ManagedStorageRootSetInventoryPoll, HostResourceError> {
        let result = (|| {
            if scan.failed || scan.finished {
                return Err(scan_refusal(
                    "managed root-set inventory scan was polled after completion or refusal",
                ));
            }
            if !(1..=ROOT_SET_MAX_POLL_WORK).contains(&work_budget) {
                return Err(managed_storage_refusal(
                    "managed_storage_inventory_incomplete",
                    "root-set poll work budget must be 1..=512",
                ));
            }
            if scan.lease_id != self.grant.lease.lease_id
                || scan.generation != self.grant.lease.generation
            {
                return Err(managed_storage_refusal(
                    "managed_storage_owner_mismatch",
                    "root-set scan belongs to another host lease generation",
                ));
            }
            self.validate_root_set_binding(scan.binding)?;
            self.renew()?;
            let polled = scan.poll_next(work_budget)?;
            self.renew()?;
            Ok(polled)
        })();
        if result.is_err() {
            scan.failed = true;
        }
        result
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn validate_root_set_binding(
        &self,
        binding: &ManagedStorageRootSetBinding,
    ) -> Result<(), HostResourceError> {
        if binding.repository != self.repository
            || binding.roots.is_empty()
            || binding.roots.len() > ROOT_SET_MAX_ROOTS
            || binding.digest != root_set_binding_digest(&binding.repository, &binding.roots)
            || binding.roots[0].root_identity() != self.root.root_identity()
            || binding.roots.iter().any(|root| {
                root.parent() != self.root.parent()
                    || root.parent_identity() != self.root.parent_identity()
                    || root.filesystem_id() != self.root.filesystem_id()
            })
        {
            return Err(managed_storage_refusal(
                "managed_storage_owner_mismatch",
                "root set must match this owner's repository cache, filesystem, and anchor root",
            ));
        }
        Ok(())
    }
}
