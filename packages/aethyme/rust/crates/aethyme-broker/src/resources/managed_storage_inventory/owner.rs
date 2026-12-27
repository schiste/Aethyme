//! Creating an owner and reserving its first charge.

use super::*;

#[allow(
    dead_code,
    reason = "managed preparation consumer remains disabled until its ownership fences are qualified"
)]
impl<'a> ManagedStorageOwner<'a> {
    pub(in super::super) fn new(
        coordinator: &'a mut HostResourceCoordinator,
        mut grant: HostResourceGrant,
        repository: &str,
        preparation_cache_root: &Path,
        materialization: &str,
        ttl_seconds: u64,
    ) -> Result<Self, HostResourceError> {
        if !(OWNER_TTL_MIN_SECONDS..=OWNER_TTL_MAX_SECONDS).contains(&ttl_seconds) {
            return Err(HostResourceError::InvalidRequest(format!(
                "managed-storage owner TTL must be {OWNER_TTL_MIN_SECONDS}..={OWNER_TTL_MAX_SECONDS} seconds"
            )));
        }
        validate_lower_hex_identifier("repository", repository, 64)?;
        validate_lower_hex_identifier("materialization", materialization, 12)?;
        if grant.lease.state != HostLeaseState::Active || grant.lease.repository != repository {
            return Err(managed_storage_refusal(
                "managed_storage_owner_mismatch",
                "owner grant must be active and belong to the requested repository",
            ));
        }
        let expected_key = crate::preparation::preparation_cache_lease_name(repository);
        let matching = grant
            .lease
            .allocations
            .iter()
            .filter(|allocation| {
                allocation.kind == "exclusive_key"
                    && allocation.key == "preparation_cache"
                    && allocation.value == expected_key
            })
            .count();
        if matching != 1 || grant.lease.allocations.len() != 1 {
            return Err(managed_storage_refusal(
                "managed_storage_owner_missing",
                "an exact preparation-cache exclusive-key grant is required",
            ));
        }

        let root = RootBinding::new(preparation_cache_root, repository, materialization)?;
        grant.lease = coordinator.renew(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
            ttl_seconds,
        )?;
        Ok(Self {
            coordinator,
            grant,
            repository: repository.into(),
            root,
            ttl_seconds,
        })
    }

    pub(crate) fn filesystem_id(&self) -> &str {
        self.root.filesystem_id()
    }

    /// A path-derived opaque identity suitable for a ManagedStorageClaimRequest.
    /// The absolute path itself is never written to the host-resource ledger.
    pub(crate) fn root_identity(&self) -> &str {
        self.root.root_identity()
    }

    /// Exact retries return status only. A new permit is returned only after a
    /// fresh-root check and insertion of a new durable reservation.
    pub(crate) fn reserve(
        &mut self,
        request: &ManagedStorageClaimRequest,
    ) -> Result<ManagedStorageAdmission, HostResourceError> {
        self.validate_request(request)?;
        self.renew()?;
        if let Some(existing) = self.coordinator.managed_storage_claim(
            &request.repository,
            &request.filesystem_id,
            &request.claim_id,
        )? {
            if existing.request != *request {
                return Err(HostResourceError::IdempotencyMismatch(
                    request.claim_id.clone(),
                ));
            }
            return Ok(ManagedStorageAdmission::Existing(existing));
        }

        self.renew()?;
        let inventory = scan_complete(&self.root, &self.grant, request)?;
        self.renew()?;
        if inventory.root_present || inventory.allocated_bytes != 0 {
            return Err(managed_storage_refusal(
                "managed_storage_root_not_fresh",
                "a new storage claim requires its exact materialization root to be absent; existing bytes need a separate backfill proof",
            ));
        }

        let free_space_root = self.root.parent().to_path_buf();
        match self
            .coordinator
            .reserve_managed_storage_with_probe(request, || {
                crate::disk_headroom::available_bytes(&free_space_root).ok_or_else(|| {
                    managed_storage_refusal(
                        "managed_storage_free_bytes_unknown",
                        "filesystem free space could not be measured; reservation is refused",
                    )
                })
            })? {
            ManagedStorageReservationResult::Created(_) => Ok(
                ManagedStorageAdmission::Materialize(ManagedStorageGrowthPermit {
                    request: request.clone(),
                    lease_id: self.grant.lease.lease_id.clone(),
                    generation: self.grant.lease.generation,
                }),
            ),
            ManagedStorageReservationResult::Existing(claim) => {
                // A caller that bypassed the exclusive-key protocol may have
                // won the idempotency race; it gets status, not a permit.
                Ok(ManagedStorageAdmission::Existing(claim))
            }
        }
    }
}
