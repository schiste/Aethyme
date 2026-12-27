//! Checking requests and permits, and renewing the owner.

use super::*;

#[allow(
    dead_code,
    reason = "managed preparation consumer remains disabled until its ownership fences are qualified"
)]
impl<'a> ManagedStorageOwner<'a> {
    pub(super) fn validate_request(
        &self,
        request: &ManagedStorageClaimRequest,
    ) -> Result<(), HostResourceError> {
        validate_managed_storage_claim_request(request)?;
        if request.repository != self.repository
            || request.materialization != self.root.materialization()
            || request.filesystem_id != self.root.filesystem_id()
            || request.root_identity != self.root.root_identity()
        {
            return Err(managed_storage_refusal(
                "managed_storage_owner_mismatch",
                "claim repository, filesystem, and root must match the held owner",
            ));
        }
        Ok(())
    }

    pub(super) fn validate_permit(
        &self,
        permit: &ManagedStorageGrowthPermit,
    ) -> Result<(), HostResourceError> {
        self.validate_request(&permit.request)?;
        if permit.lease_id != self.grant.lease.lease_id
            || permit.generation != self.grant.lease.generation
        {
            return Err(managed_storage_refusal(
                "managed_storage_permit_owner_mismatch",
                "materialization permit belongs to another exclusive owner generation",
            ));
        }
        Ok(())
    }

    pub(super) fn renew(&mut self) -> Result<(), HostResourceError> {
        self.grant.lease = self.coordinator.renew(
            &self.grant.lease.lease_id,
            self.grant.lease.generation,
            &self.grant.ownership_token,
            self.ttl_seconds,
        )?;
        Ok(())
    }
}
