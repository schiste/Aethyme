//! Setting a managed-storage policy.

use super::*;

impl HostResourceCoordinator {
    /// Install or update an explicit policy. Lowering a cap preserves existing
    /// charges; future reservations refuse until usage fits the new cap.
    #[allow(
        dead_code,
        reason = "managed preparation consumer remains disabled until its ownership fences are qualified"
    )]
    pub(crate) fn set_managed_storage_policy(
        &mut self,
        policy: &ManagedStoragePolicy,
    ) -> Result<(), HostResourceError> {
        self.set_managed_storage_policy_with_row_limit(
            policy,
            MAX_MANAGED_STORAGE_ROWS_PER_REPOSITORY,
        )
    }

    pub(super) fn set_managed_storage_policy_with_row_limit(
        &mut self,
        policy: &ManagedStoragePolicy,
        row_limit: i64,
    ) -> Result<(), HostResourceError> {
        validate_managed_storage_policy(policy)?;
        let digest = managed_storage_policy_digest(policy)?;
        let cap = managed_storage_i64("managed_cap_bytes", policy.managed_cap_bytes)?;
        let reserve = managed_storage_i64("free_reserve_bytes", policy.free_reserve_bytes)?;
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM managed_storage_policies
             WHERE repository=?1 AND filesystem_id=?2)",
            params![policy.repository, policy.filesystem_id],
            |row| row.get(0),
        )?;
        if !exists {
            ensure_managed_storage_row_capacity(&tx, &policy.repository, row_limit)?;
        }
        tx.execute(
            "INSERT INTO managed_storage_policies
             (repository,filesystem_id,managed_cap_bytes,free_reserve_bytes,policy_digest,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6)
             ON CONFLICT(repository,filesystem_id) DO UPDATE SET
             managed_cap_bytes=excluded.managed_cap_bytes,
             free_reserve_bytes=excluded.free_reserve_bytes,
             policy_digest=excluded.policy_digest,updated_at=excluded.updated_at",
            params![policy.repository, policy.filesystem_id, cap, reserve, digest, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Reserve against the configured managed cap and a current free-space
    /// probe. The probe runs only after this method has acquired the immediate
    /// transaction, so another broker reservation cannot settle between the
    /// observation and admission. The filesystem can still be changed by
    /// unrelated writers after the observation; this is not a physical quota.
    pub(super) fn reserve_managed_storage_with_probe<F>(
        &mut self,
        request: &ManagedStorageClaimRequest,
        free_space: F,
    ) -> Result<ManagedStorageReservationResult, HostResourceError>
    where
        F: FnOnce() -> Result<u64, HostResourceError>,
    {
        self.reserve_managed_storage_with_row_limit_and_probe(
            request,
            free_space,
            MAX_MANAGED_STORAGE_ROWS_PER_REPOSITORY,
        )
    }

    pub(super) fn reserve_managed_storage_with_row_limit_and_probe<F>(
        &mut self,
        request: &ManagedStorageClaimRequest,
        free_space: F,
        row_limit: i64,
    ) -> Result<ManagedStorageReservationResult, HostResourceError>
    where
        F: FnOnce() -> Result<u64, HostResourceError>,
    {
        self.reserve_managed_storage_with_baseline(request, free_space, row_limit, None)
    }
}
