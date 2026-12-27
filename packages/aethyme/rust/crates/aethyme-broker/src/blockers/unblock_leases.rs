//! Resolving lease blockers.

use super::*;

impl Broker {
    pub(super) fn unblock_resource_lease(
        &mut self,
        request: &UnblockRequest,
        lease_id: &str,
    ) -> Result<UnblockOutcome, BrokerOpError> {
        let resource_error =
            |error: crate::HostResourceError| BrokerOpError::InvalidCoordinatedOperation {
                reason: error.to_string(),
            };
        let blocker = self
            .resource_lease_blockers()?
            .into_iter()
            .find(|blocker| blocker.id == request.id);
        let resource_db_path = self.captured_host_resource_db_path()?;
        let mut coordinator =
            crate::HostResourceCoordinator::open(resource_db_path).map_err(resource_error)?;
        let lease = coordinator
            .list(false)
            .map_err(resource_error)?
            .into_iter()
            .find(|lease| lease.lease_id == lease_id)
            .ok_or_else(|| BrokerOpError::InvalidCoordinatedOperation {
                reason: format!("resource lease {lease_id} is not held; nothing to clear"),
            })?;
        if let Some(pid) = lease
            .holder_pid
            .filter(|pid| process_alive(i64::from(*pid)))
        {
            return Ok(refuse(
                request,
                BlockerKind::ResourceLease,
                format!("resource lease {lease_id} is held by live pid {pid}; it is in use"),
                Vec::new(),
                false,
            ));
        }
        if lease.state != crate::HostLeaseState::Quarantined {
            return Ok(refuse(
                request,
                BlockerKind::ResourceLease,
                format!(
                    "resource lease {lease_id} is {}, not quarantined",
                    lease.state.as_str()
                ),
                Vec::new(),
                false,
            ));
        }
        let generation =
            match request.confirm.as_deref() {
                Some(confirm) => confirm.parse::<u64>().map_err(|_| {
                    BrokerOpError::InvalidCoordinatedOperation {
                        reason: "--confirm must be the lease's full numeric generation".into(),
                    }
                })?,
                None if blocker
                    .as_ref()
                    .is_some_and(|b| b.safe_to_clear_automatically) =>
                {
                    lease.generation
                }
                None => {
                    return Ok(refuse(
                        request,
                        BlockerKind::ResourceLease,
                        format!(
                            "resource lease {lease_id} may still have residue on the host \
                         (containers, volumes, ports) and its owning session is not closed; \
                         inspect its allocations, then confirm generation {}",
                            lease.generation
                        ),
                        vec![format!("--confirm {}", lease.generation)],
                        false,
                    ));
                }
            };
        let released = coordinator
            .reconcile(lease_id, generation)
            .map_err(resource_error)?;
        self.record_cleared(
            request,
            BlockerKind::ResourceLease,
            serde_json::json!({ "generation": released.generation }),
        )?;
        Ok(UnblockOutcome::Cleared(UnblockReport {
            id: request.id.clone(),
            kind: BlockerKind::ResourceLease,
            cleared: true,
            still_blocked_by: Vec::new(),
            action: format!(
                "resource lease {lease_id} generation {} {}",
                released.generation,
                released.state.as_str()
            ),
        }))
    }

    pub(super) fn unblock_path_lease(
        &mut self,
        request: &UnblockRequest,
        lease_id: i64,
    ) -> Result<UnblockOutcome, BrokerOpError> {
        let lease = self
            .store()
            .active_leases()?
            .into_iter()
            .find(|lease| lease.id == lease_id)
            .ok_or_else(|| BrokerOpError::InvalidCoordinatedOperation {
                reason: format!("lease {lease_id} is not active; nothing to clear"),
            })?;
        let session = self.store().session(lease.session_id)?;
        if session.status != SessionStatus::Stale || Path::new(&session.worktree_path).exists() {
            let queue = self.store_ref().merge_queue().ok();
            let remedy = self.stale_lease_remedy(&session, queue.as_deref());
            let reason = match remedy.pending {
                // `finish` would refuse too: name the step that delivers the
                // work instead of a command that cannot clear the lease (#637).
                Some(pending) => format!(
                    "lease {lease_id} on {} belongs to session {} ({}); {pending}, so finish \
                     refuses until that work is delivered: {}",
                    lease.path,
                    session.id,
                    session.status.as_str(),
                    remedy.clear
                ),
                None => format!(
                    "lease {lease_id} on {} belongs to session {} ({}) whose worktree may hold \
                     uncommitted work; release it from that session or finish it: aethyme broker \
                     finish --session {} (or aethyme broker finish close --session {} to keep \
                     the checkout on disk)",
                    lease.path,
                    session.id,
                    session.status.as_str(),
                    session.id,
                    session.id
                ),
            };
            return Ok(refuse(
                request,
                BlockerKind::PathLease,
                reason,
                Vec::new(),
                false,
            ));
        }
        self.store().release_lease(session.id, &lease.path)?;
        Ok(UnblockOutcome::Cleared(UnblockReport {
            id: request.id.clone(),
            kind: BlockerKind::PathLease,
            cleared: true,
            still_blocked_by: Vec::new(),
            action: format!(
                "lease {lease_id} on {} released from session {}",
                lease.path, session.id
            ),
        }))
    }
}
