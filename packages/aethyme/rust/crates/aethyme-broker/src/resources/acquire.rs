//! One acquisition attempt and recovering a request.

use super::*;

impl HostResourceCoordinator {
    /// Acquires the whole bundle in one immediate SQLite transaction.
    pub fn acquire(
        &mut self,
        request: &HostResourceRequest,
    ) -> Result<HostResourceGrant, HostResourceError> {
        self.acquire_inner(request, false)
    }

    /// A request without a waiter registration is admitted as if it arrived
    /// after every live waiter, so it cannot take what they demand.
    pub(super) fn acquire_inner(
        &mut self,
        request: &HostResourceRequest,
        supervised: bool,
    ) -> Result<HostResourceGrant, HostResourceError> {
        self.acquire_attempt(request, supervised, None, now_ms())?
            .result
            .map_err(HostResourceError::from)
    }

    /// One immediate transaction: reap dead waiters, then grant the bundle if
    /// it fits both current holders and the reservations of earlier live
    /// waiters. On ordinary contention with a registration, record or refresh
    /// this request's waiter row; otherwise an unchanged attempt rolls back
    /// without writing, so it does not wake other waiters.
    pub(super) fn acquire_attempt(
        &mut self,
        request: &HostResourceRequest,
        supervised: bool,
        registration: Option<&wait_queue::WaitRegistration>,
        now: i64,
    ) -> Result<AcquireAttempt, HostResourceError> {
        validate_request(request)?;
        let digest = if supervised {
            supervised_request_digest(request)?
        } else {
            request_digest(request)?
        };
        let demands = wait_queue::request_demands(request);
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        quarantine_reclaimable(&tx, now)?;
        let (live, reaped) = wait_queue::reap_dead_waiters(&tx, now)?;
        if let Some((existing_digest, state, token)) = tx.query_row(
            "SELECT request_digest,state,ownership_token FROM resource_leases WHERE request_id=?1",
            [&request.request_id],
            |row| Ok((row.get::<_,String>(0)?, row.get::<_,String>(1)?, row.get::<_,String>(2)?)),
        ).optional()? {
            if existing_digest != digest { return Err(HostResourceError::IdempotencyMismatch(request.request_id.clone())); }
            if supervised {
                return Err(HostResourceError::RequestNotActive {
                    request_id: request.request_id.clone(),
                    state: "already used by a supervised run".into(),
                });
            }
            if state != "active" { return Err(HostResourceError::RequestNotActive { request_id: request.request_id.clone(), state }); }
            let lease = load_lease(&tx, "request_id", &request.request_id)?.ok_or_else(|| HostResourceError::LeaseNotFound(request.request_id.clone()))?;
            wait_queue::delete_waiter(&tx, &request.request_id, None)?;
            tx.commit()?;
            return Ok(AcquireAttempt {
                result: Ok(HostResourceGrant { lease, ownership_token: token }),
                ticket: None,
                reaped,
                times_skipped: 0,
                queue: wait_queue::queue_report(&demands, &[], &[], None, &[], now),
            });
        }
        let (own, ahead) = wait_queue::split_queue(&live, &request.request_id);
        if own.is_some_and(|own| own.request_digest != digest) {
            return Err(HostResourceError::IdempotencyMismatch(
                request.request_id.clone(),
            ));
        }
        let occupied = load_occupied(&tx)?;
        let (allocations, mut conflicts) =
            plan_allocations(request, &occupied, memory_admission_for(request))?;
        append_queue_conflicts(request, &occupied, &ahead, &mut conflicts);
        if !conflicts.is_empty() {
            let code = aggregate_conflict_code(&conflicts).to_string();
            let contention = code == "resource_contention";
            let (queue, ticket) = if code == ORPHANED_HOLDER_CONFLICT_CODE {
                quarantine_conflicting_orphaned_holders(&tx, now, &conflicts, &occupied)?;
                if own.is_some() {
                    // Waiting cannot resolve this refusal; stop reserving.
                    wait_queue::delete_waiter(&tx, &request.request_id, None)?;
                }
                let queue = wait_queue::queue_report(&demands, &occupied, &live, own, &ahead, now);
                // This commits the existing safe cleanup sweep plus quarantine
                // for the exact dead owners behind the non-waitable result.
                // Named allocations remain, and rejected-bundle allocations
                // are not inserted before this branch.
                tx.commit()?;
                (queue, None)
            } else {
                let registration = registration.filter(|_| contention);
                let contended = wait_queue::contended_demands(request, &demands, &conflicts);
                let reserved = wait_queue::next_reservation(&demands, contended.as_deref(), own);
                let settle = reaped > 0
                    || (!contention && own.is_some())
                    || registration.is_some_and(|registration| {
                        wait_queue::registration_needs_write(own, &reserved, registration, now)
                    });
                let queue = wait_queue::queue_report(&demands, &occupied, &live, own, &ahead, now);
                // A retryable refusal rolls back the opportunistic quarantine
                // sweep; only waiter bookkeeping is written, separately.
                drop(tx);
                if settle {
                    let refreshed = self.settle_waiter(
                        request,
                        &digest,
                        &demands,
                        contended.as_deref(),
                        registration,
                        !contention,
                        now,
                    )?;
                    let (own, ahead) = wait_queue::split_queue(&refreshed, &request.request_id);
                    (
                        wait_queue::queue_report(&demands, &occupied, &refreshed, own, &ahead, now),
                        own.map(|own| own.ticket),
                    )
                } else {
                    (queue, own.map(|own| own.ticket))
                }
            };
            let message = conflicts
                .iter()
                .map(|c| format!("{}: {}", c.resource_key, c.reason))
                .collect::<Vec<_>>()
                .join("; ");
            return Ok(AcquireAttempt {
                result: Err(AttemptConflict {
                    code,
                    message,
                    conflicts,
                }),
                ticket,
                reaped,
                times_skipped: 0,
                queue,
            });
        }
        let generation: i64 = tx.query_row(
            "UPDATE meta SET value=value+1 WHERE key='generation' RETURNING value",
            [],
            |row| row.get(0),
        )?;
        let lease_id = random_hex(&tx, 16)?;
        let ownership_token = random_hex(&tx, 32)?;
        let expires_at = now.saturating_add((request.ttl_seconds as i64).saturating_mul(1_000));
        tx.execute(
            "INSERT INTO resource_leases (lease_id,request_id,request_digest,repository,worktree_fingerprint,run_id,generation,ownership_token,state,holder_pid,created_at,expires_at,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,'active',?9,?10,?11,?10)",
            params![lease_id,request.request_id,digest,request.repository,request.worktree_fingerprint,request.run_id,generation,ownership_token,request.holder_pid.map(i64::from),now,expires_at])?;
        if supervised {
            tx.execute(
                "INSERT INTO resource_supervised_capacity_holds(lease_id,generation,created_at) VALUES (?1,?2,?3)",
                params![lease_id, generation, now],
            )?;
        }
        for allocation in &allocations {
            tx.execute(
                "INSERT INTO resource_allocations VALUES (?1,?2,?3,?4,?5,?6)",
                params![
                    lease_id,
                    allocation.key,
                    allocation.kind,
                    allocation.value,
                    allocation.units.map(i64::from),
                    allocation.capacity_limit.map(i64::from)
                ],
            )?;
        }
        let lease = load_lease(&tx, "lease_id", &lease_id)?
            .ok_or_else(|| HostResourceError::LeaseNotFound(lease_id.clone()))?;
        wait_queue::record_skips(&tx, &ahead, &demands, &lease_id)?;
        if own.is_some() {
            wait_queue::delete_waiter(&tx, &request.request_id, None)?;
        }
        let queue = wait_queue::queue_report(&demands, &occupied, &live, own, &ahead, now);
        tx.commit()?;
        Ok(AcquireAttempt {
            result: Ok(HostResourceGrant {
                lease,
                ownership_token,
            }),
            ticket: None,
            reaped,
            times_skipped: own.map_or(0, |own| own.times_skipped),
            queue,
        })
    }
}
