//! Reserving managed storage against a baseline.

use super::*;

impl HostResourceCoordinator {
    pub(super) fn reserve_managed_storage_with_baseline<F>(
        &mut self,
        request: &ManagedStorageClaimRequest,
        free_space: F,
        row_limit: i64,
        baseline: Option<ManagedStorageMutationBaseline>,
    ) -> Result<ManagedStorageReservationResult, HostResourceError>
    where
        F: FnOnce() -> Result<u64, HostResourceError>,
    {
        validate_managed_storage_claim_request(request)?;
        let request_digest = managed_storage_claim_digest(request)?;
        let requested_i64 = managed_storage_i64("reserved_bytes", request.reserved_bytes)?;
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;

        let existing = load_managed_storage_claim(
            &tx,
            &request.repository,
            &request.filesystem_id,
            &request.claim_id,
        )?;
        if let Some(claim) = &existing {
            if claim.request_digest != request_digest || claim.request != *request {
                return Err(HostResourceError::IdempotencyMismatch(
                    request.claim_id.clone(),
                ));
            }
            let lineage = load_managed_storage_lineage(
                &tx,
                &request.repository,
                &request.filesystem_id,
                &request.claim_id,
            )?;
            if lineage
                .as_ref()
                .and_then(|row| row.predecessor_claim_id.as_deref())
                != baseline
                    .as_ref()
                    .map(|value| value.predecessor_claim_id.as_str())
            {
                return Err(HostResourceError::IdempotencyMismatch(
                    request.claim_id.clone(),
                ));
            }
            tx.commit()?;
            return Ok(ManagedStorageReservationResult::Existing(claim.clone()));
        }

        if let Some(baseline) = &baseline {
            let previous = load_managed_storage_claim(
                &tx,
                &request.repository,
                &request.filesystem_id,
                &baseline.predecessor_claim_id,
            )?
            .ok_or_else(|| {
                managed_storage_refusal(
                    "managed_storage_predecessor_missing",
                    "the charged predecessor claim does not exist",
                )
            })?;
            let previous_lineage = load_managed_storage_lineage(
                &tx,
                &request.repository,
                &request.filesystem_id,
                &baseline.predecessor_claim_id,
            )?;
            if previous.state != ManagedStorageClaimState::Charged
                || previous.measured_bytes != Some(baseline.measured_bytes)
                || previous.request.materialization != request.materialization
                || previous.request.root_identity != request.root_identity
                || previous_lineage.as_ref().is_none_or(|row| {
                    row.superseded_by_claim_id.is_some()
                        || row.root_instance_id.as_deref()
                            != Some(baseline.root_instance_id.as_str())
                })
            {
                return Err(managed_storage_refusal(
                    "managed_storage_predecessor_stale",
                    "predecessor is not the current charge for this exact root instance",
                ));
            }
        }

        ensure_managed_storage_row_capacity(&tx, &request.repository, row_limit)?;

        let policy = load_managed_storage_policy(&tx, &request.repository, &request.filesystem_id)?
            .ok_or_else(|| {
                managed_storage_refusal(
                    "managed_storage_policy_missing",
                    "an explicit repository and filesystem storage cap is required",
                )
            })?;

        let unresolved: Option<(String, String, String)> = tx
            .query_row(
                "SELECT repository,claim_id,state FROM managed_storage_claims
             WHERE filesystem_id=?1 AND state IN ('reserved','uncertain') LIMIT 1",
                [&request.filesystem_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if let Some((repository, claim_id, state)) = unresolved {
            let (code, detail) = if state == "uncertain" {
                (
                    "managed_storage_inventory_uncertain",
                    "has an uncertain size",
                )
            } else {
                (
                    "managed_storage_materialization_pending",
                    "has an unresolved materialization reservation",
                )
            };
            return Err(managed_storage_refusal(
                code,
                &format!(
                    "claim {claim_id:?} for repository {repository:?} on this filesystem {detail}; reconcile it before admitting another allocation"
                ),
            ));
        }

        let managed_used = managed_storage_sum(
            &tx,
            "SELECT COALESCE(SUM(CASE
                 WHEN state='released' OR EXISTS (
                     SELECT 1 FROM managed_storage_claim_lineage l
                     WHERE l.repository=managed_storage_claims.repository
                       AND l.filesystem_id=managed_storage_claims.filesystem_id
                       AND l.claim_id=managed_storage_claims.claim_id
                       AND l.superseded_by_claim_id IS NOT NULL
                 ) THEN 0
                 WHEN state='reserved' THEN reserved_bytes
                 ELSE COALESCE(measured_bytes,reserved_bytes)
             END),0)
             FROM managed_storage_claims WHERE repository=?1 AND filesystem_id=?2",
            params![request.repository, request.filesystem_id],
        )?;
        let added_managed_bytes = request.reserved_bytes;
        let projected = managed_used
            .checked_add(added_managed_bytes)
            .ok_or_else(|| {
                managed_storage_refusal(
                    "managed_storage_budget_overflow",
                    "managed storage arithmetic overflowed",
                )
            })?;
        if projected > policy.policy.managed_cap_bytes {
            return Err(managed_storage_refusal(
                "managed_storage_budget_exceeded",
                &format!(
                    "request would use {projected} bytes against an explicit {} byte cap",
                    policy.policy.managed_cap_bytes
                ),
            ));
        }

        let outstanding = managed_storage_sum(
            &tx,
            "SELECT COALESCE(SUM(reserved_bytes),0)
             FROM managed_storage_claims WHERE filesystem_id=?1 AND state='reserved'",
            [&request.filesystem_id],
        )?;
        let added_free_reservation = request.reserved_bytes;
        let required_free = policy
            .policy
            .free_reserve_bytes
            .checked_add(outstanding)
            .and_then(|value| value.checked_add(added_free_reservation))
            .ok_or_else(|| {
                managed_storage_refusal(
                    "managed_storage_reserve_overflow",
                    "filesystem reserve arithmetic overflowed",
                )
            })?;
        // Keep the fallible filesystem sample inside this transaction. Exact
        // retries returned above without probing; new admissions observe disk
        // only after serializing against other broker claim settlement.
        let free_bytes = free_space()?;
        if free_bytes < required_free {
            return Err(managed_storage_refusal(
                "managed_storage_free_reserve",
                &format!(
                    "request needs {required_free} free bytes including outstanding reservations; observed {free_bytes}"
                ),
            ));
        }

        let policy_digest = policy.policy_digest.clone();
        tx.execute(
            "INSERT INTO managed_storage_claims
             (repository,filesystem_id,claim_id,request_digest,policy_digest,
              policy_cap_bytes,policy_free_reserve_bytes,materialization,root_identity,
              state,requested_bytes,reserved_bytes,measured_bytes,release_receipt_digest,
              created_at,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,'reserved',?10,?10,NULL,NULL,?11,?11)",
            params![
                request.repository,
                request.filesystem_id,
                request.claim_id,
                request_digest,
                policy_digest,
                managed_storage_i64("managed_cap_bytes", policy.policy.managed_cap_bytes)?,
                managed_storage_i64("free_reserve_bytes", policy.policy.free_reserve_bytes)?,
                request.materialization,
                request.root_identity,
                requested_i64,
                now
            ],
        )?;
        let (predecessor_claim_id, baseline_bytes, root_instance_id) = baseline
            .map(|baseline| {
                (
                    Some(baseline.predecessor_claim_id),
                    baseline.measured_bytes,
                    Some(baseline.root_instance_id),
                )
            })
            .unwrap_or((None, 0, None));
        tx.execute(
            "INSERT INTO managed_storage_claim_lineage
             (repository,filesystem_id,claim_id,predecessor_claim_id,baseline_bytes,
              root_instance_id,superseded_by_claim_id,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,NULL,?7)",
            params![
                request.repository,
                request.filesystem_id,
                request.claim_id,
                predecessor_claim_id,
                managed_storage_i64("baseline_bytes", baseline_bytes)?,
                root_instance_id,
                now
            ],
        )?;
        let claim = load_managed_storage_claim(
            &tx,
            &request.repository,
            &request.filesystem_id,
            &request.claim_id,
        )?
        .ok_or_else(|| {
            HostResourceError::InvalidRequest(
                "managed storage reservation disappeared inside its transaction".into(),
            )
        })?;
        tx.commit()?;
        Ok(ManagedStorageReservationResult::Created(claim))
    }
}
