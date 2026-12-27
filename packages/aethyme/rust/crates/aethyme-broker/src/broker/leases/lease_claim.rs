//! Claiming a path and reading who holds it.

use super::*;

impl Broker {
    /// Active leases held by the given sessions.
    pub(in super::super) fn coordinating_leases(
        &self,
        coordinating: &std::collections::BTreeSet<i64>,
    ) -> Result<Vec<crate::types::Lease>, BrokerOpError> {
        Ok(self
            .store
            .active_leases()?
            .into_iter()
            .filter(|lease| coordinating.contains(&lease.session_id))
            .collect())
    }

    /// Claim an explicit write lease. Another session's lease never refuses
    /// the claim: every overlapping lease of a live session, and every
    /// explicit lease, is returned as a warning with how to coordinate;
    /// leases implied by stale sessions' old edits are omitted.
    pub fn claim_lease(
        &mut self,
        session_id: i64,
        path: &str,
        ttl_ms: Option<i64>,
    ) -> Result<LeaseClaimReport, BrokerOpError> {
        let preparation = LeaseClaimPreparation::start(lease_claim_preparation_budget_ms());
        preparation.check()?;
        let session = self.store.session(session_id)?;
        preparation.check()?;
        if session.status.is_closed() {
            return Err(BrokerOpError::ClosedSessionOperation {
                session_id,
                repository_root: self.main_root().display().to_string(),
            });
        }
        let path = normalize_lease_path(path)?;
        preparation.check()?;
        let _git_deadline = crate::git::limit_git_until(preparation.deadline);
        // Explicit leases are authoritative records, not inferred Git edits.
        // The current holder policy and overlapping records below decide this
        // claim; refreshing every working checkout and classifying unrelated
        // overlaps is diagnostic work, not a prerequisite for authorization.
        // Keep implicit warnings at their recorded snapshot and do not advance
        // the global refresh timestamp here.
        preparation.check()?;
        // Holder liveness only decides between overlapping leases, and working
        // it out visits every live session, so a claim nobody overlaps skips it.
        if self.lease_blockers(session_id, &path)?.is_empty() {
            self.store.claim_lease(session_id, &path, ttl_ms)?;
            return Ok(LeaseClaimReport {
                session_id,
                path,
                accepted: true,
                blockers: Vec::new(),
                warnings: Vec::new(),
            });
        }
        let holders = self.lease_holders()?;
        preparation.check()?;
        let mut warnings = Vec::new();
        // Read after the holders: assessing liveness updates the holder status
        // these rows report.
        for mut lease in self.lease_blockers(session_id, &path)? {
            if lease.kind == LeaseKind::Implicit && !holders.is_live(lease.session_id) {
                continue;
            }
            if let Some(status) = holders.status_of(lease.session_id) {
                lease.holder_status = Some(status.as_str().to_string());
            }
            lease.reason = Some(holders.overlap_reason(session_id, &lease));
            warnings.push(lease);
        }
        preparation.check()?;
        self.attach_overlap_changes(session_id, std::slice::from_ref(&path), &mut warnings);
        // Keep the deadline immediately adjacent to the only explicit-claim
        // write. A timeout in preparation never inserts a claim row or emits
        // `lease.claimed`; the storage transaction itself is not interrupted.
        preparation.check()?;
        self.store.claim_lease(session_id, &path, ttl_ms)?;
        Ok(LeaseClaimReport {
            session_id,
            path,
            accepted: true,
            blockers: Vec::new(),
            warnings,
        })
    }

    /// Each live session's derived status right now.
    pub(crate) fn lease_holders(&mut self) -> Result<LeaseHolders, BrokerOpError> {
        let live = self
            .agents(crate::clock::epoch_ms())?
            .into_iter()
            .filter(|agent| {
                matches!(
                    agent.derived_status,
                    SessionStatus::Active | SessionStatus::Idle
                )
            })
            .map(|agent| (agent.session.id, agent.derived_status))
            .collect::<std::collections::HashMap<_, _>>();
        // A holder gone past its stale grace is no longer live (#360); its
        // leases are still listed.
        let mut live = live;
        for session_id in self.sessions_released_by_grace()? {
            live.remove(&session_id);
        }
        Ok(LeaseHolders::new(live))
    }

    /// Record, once per holder, that a live session's holder process is
    /// gone, so its leases' stale grace runs from the first sighting (#360).
    pub fn record_gone_lease_holders(&mut self) -> Result<(), BrokerOpError> {
        let Some(table) = crate::session_holder::ProcessTable::snapshot() else {
            return Ok(());
        };
        let mut sessions: Vec<i64> = self
            .store
            .active_leases()?
            .iter()
            .map(|lease| lease.session_id)
            .collect();
        sessions.sort_unstable();
        sessions.dedup();
        crate::lease_liveness::record_gone_holders(&mut self.store, &sessions, &table)?;
        Ok(())
    }
}
