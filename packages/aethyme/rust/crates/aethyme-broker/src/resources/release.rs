//! Releasing and quarantining leases.

use super::*;

impl HostResourceCoordinator {
    pub fn release(
        &mut self,
        lease_id: &str,
        generation: u64,
        token: &str,
    ) -> Result<HostResourceLease, HostResourceError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        quarantine_reclaimable(&tx, now)?;
        verify_ownership(&tx, lease_id, generation, token, false)?;
        if has_supervised_capacity_hold(&tx, lease_id, generation)? {
            return Err(HostResourceError::InvalidRequest(
                "supervised resource hold requires verified terminal release or reconciliation"
                    .into(),
            ));
        }
        tx.execute("UPDATE resource_leases SET state='released',released_at=?2,updated_at=?2 WHERE lease_id=?1 AND state!='released'", params![lease_id,now])?;
        let lease = load_lease(&tx, "lease_id", lease_id)?
            .ok_or_else(|| HostResourceError::LeaseNotFound(lease_id.into()))?;
        tx.commit()?;
        Ok(lease)
    }

    pub(super) fn release_supervised_verified(
        &mut self,
        lease_id: &str,
        generation: u64,
        token: &str,
    ) -> Result<HostResourceLease, HostResourceError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        quarantine_reclaimable(&tx, now)?;
        verify_ownership(&tx, lease_id, generation, token, false)?;
        if !has_supervised_capacity_hold(&tx, lease_id, generation)? {
            return Err(HostResourceError::InvalidRequest(
                "supervised terminal release requires its generation-bound hold".into(),
            ));
        }
        tx.execute(
            "DELETE FROM resource_supervised_capacity_holds WHERE lease_id=?1 AND generation=?2",
            params![lease_id, generation as i64],
        )?;
        tx.execute(
            "UPDATE resource_leases SET state='released',released_at=?2,updated_at=?2 \
             WHERE lease_id=?1 AND state!='released'",
            params![lease_id, now],
        )?;
        let lease = load_lease(&tx, "lease_id", lease_id)?
            .ok_or_else(|| HostResourceError::LeaseNotFound(lease_id.into()))?;
        tx.commit()?;
        Ok(lease)
    }

    /// Conservatively fence a grant whose exact cleanup or renewal authority
    /// could not be proven. Quarantined allocations require generation-bound
    /// reconciliation and are never silently reused.
    pub fn quarantine(
        &mut self,
        lease_id: &str,
        generation: u64,
        token: &str,
    ) -> Result<HostResourceLease, HostResourceError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        verify_ownership(&tx, lease_id, generation, token, false)?;
        tx.execute(
            "UPDATE resource_leases SET state='quarantined',updated_at=?2
             WHERE lease_id=?1 AND state='active'",
            params![lease_id, now],
        )?;
        let lease = load_lease(&tx, "lease_id", lease_id)?
            .ok_or_else(|| HostResourceError::LeaseNotFound(lease_id.into()))?;
        tx.commit()?;
        Ok(lease)
    }

    /// Preview the existing capacity reaper without changing lease states,
    /// allocations or observations. Apply never consumes this projection:
    /// it independently rechecks holder absence and generation-bound fences.
    pub fn preview_dead_holders(&self) -> Result<HostResourceReapPreview, HostResourceError> {
        let now = now_ms();
        let tx = self.conn.unchecked_transaction()?;
        let mut preview = HostResourceReapPreview {
            schema: "aethyme.host-resource-reap-preview/v1",
            evaluated_at_ms: now,
            would_reclaim_capacity_units: 0,
            candidates: Vec::new(),
            not_reaped: Vec::new(),
        };
        let any_retained_lease: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM resource_leases WHERE state!='released')",
            [],
            |row| row.get(0),
        )?;
        if !any_retained_lease {
            // First-use read-only opens use a v1 in-memory registry. There is
            // nothing to reconcile and no need to initialize newer tables.
            tx.commit()?;
            return Ok(preview);
        }
        if validate_schema(&tx)? != HOST_RESOURCE_STORE_SCHEMA_VERSION {
            return Err(HostResourceError::InvalidRequest(
                "reap preview needs a coordinated writable upgrade of this legacy registry; no changes made".into(),
            ));
        }
        // Keep existing managed-storage floors and query only their known
        // tables. Older producer records without immutable settlement proof
        // remain fenced; preview never activates a schema.
        validate_managed_storage_schema_supported(&tx)?;
        for candidate in pending_reap_candidates(&tx)? {
            if !holder_process_is_gone(candidate.holder_pid) {
                if candidate.quarantined || candidate.expires_at <= now {
                    preview.not_reaped.push(HostResourceNotReapedLease {
                        lease_id: candidate.lease_id,
                        reason: HostResourceNotReapedReason::NotProvenGone,
                    });
                }
                continue;
            }
            if candidate.unresolved_preparation {
                // The real reaper's insertion trigger keeps this fence. Its
                // projection must not promise capacity that cannot be freed.
                continue;
            }
            let (capacity_units, named_allocations): (u32, u64) = tx.query_row(
                "SELECT COALESCE(SUM(CASE WHEN kind='capacity' THEN units ELSE 0 END), 0),
                        COUNT(CASE WHEN kind!='capacity' THEN 1 END)
                 FROM resource_allocations WHERE lease_id=?1",
                [&candidate.lease_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            preview.would_reclaim_capacity_units = preview
                .would_reclaim_capacity_units
                .saturating_add(capacity_units);
            preview.candidates.push(HostResourceReapLease {
                lease_id: candidate.lease_id,
                generation: candidate.generation,
                holder_pid: candidate.holder_pid as u32,
                capacity_units,
                state: if named_allocations == 0 {
                    HostLeaseState::Released
                } else {
                    HostLeaseState::Quarantined
                },
            });
        }
        tx.commit()?;
        Ok(preview)
    }
}
