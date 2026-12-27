//! The status snapshot, and unblocking by reference.

use super::*;

impl Broker {
    /// Recorded blocker observations for routine status. Recovery commands need
    /// fresh worktree inspection and are deliberately deferred to `broker unblock`.
    pub(crate) fn blocker_status_advice_snapshot(&self) -> Vec<crate::StatusAdvice> {
        let report = self.collect_blockers_with_recovery(false);
        let mut advice = Vec::new();
        if let Some(mut item) = status_advice(&report.blockers) {
            item.reason = "recorded coordination blockers; worktree recovery remedies have not been inspected";
            let count = report
                .blockers
                .iter()
                .filter(|blocker| {
                    !matches!(
                        blocker.kind,
                        BlockerKind::GateCache | BlockerKind::ActionRequired
                    )
                })
                .count();
            item.summary = format!(
                "{count} blocker observations across broker stores; run `aethyme broker unblock` to inspect recovery remedies"
            );
            item.commands = vec!["aethyme broker unblock".into()];
            advice.push(item);
        }
        if !report.unavailable.is_empty() {
            advice.push(crate::StatusAdvice {
                id: "blockers.sources-unavailable",
                severity: crate::StatusAdviceSeverity::Warning,
                reason: "some blocker sources could not be read; recorded counts are incomplete",
                summary: format!(
                    "{} blocker sources unavailable; inspect before recovery",
                    report.unavailable.len()
                ),
                session_id: None,
                queue_entry_id: None,
                evidence: report
                    .unavailable
                    .into_iter()
                    .map(|error| format!("{}: {}", error.source, error.error))
                    .collect(),
                commands: vec!["aethyme broker unblock".into()],
            });
        }
        advice
    }

    /// Clear one blocker through the recovery path its store already has.
    pub fn unblock(&mut self, request: &UnblockRequest) -> Result<UnblockOutcome, BrokerOpError> {
        let target = BlockerRef::parse(&request.id)
            .map_err(|reason| BrokerOpError::InvalidCoordinatedOperation { reason })?;
        let outcome = self.unblock_target(request, &target)?;
        let UnblockOutcome::Cleared(mut report) = outcome else {
            return Ok(outcome);
        };
        if is_write_recovery_half(report.kind) {
            report.still_blocked_by = self
                .blockers()
                .blockers
                .into_iter()
                .filter(|blocker| is_write_recovery_half(blocker.kind))
                .map(|blocker| blocker.id)
                .collect();
            if !report.still_blocked_by.is_empty() {
                report.action = format!(
                    "{}; not recovered yet, still blocked by {} (run `{UNBLOCK}` for the order)",
                    report.action,
                    report.still_blocked_by.join(", ")
                );
            }
        }
        Ok(UnblockOutcome::Cleared(report))
    }

    fn unblock_target(
        &mut self,
        request: &UnblockRequest,
        target: &BlockerRef,
    ) -> Result<UnblockOutcome, BrokerOpError> {
        match target {
            BlockerRef::Operation(id) => self.unblock_operation(request, *id),
            BlockerRef::HostOperation(hex) => self.unblock_host_operation(request, hex),
            BlockerRef::ResourceLease(lease_id) => self.unblock_resource_lease(request, lease_id),
            BlockerRef::PathLease(lease_id) => self.unblock_path_lease(request, *lease_id),
            BlockerRef::GateCache { gate, tree } => self.unblock_gate_cache(request, gate, tree),
            BlockerRef::Pidfile { session_id, gate } => {
                self.unblock_pidfile(request, *session_id, gate)
            }
            BlockerRef::ActionRequired(session_id) => {
                let path = self.action_required_path(*session_id)?;
                Ok(refuse(
                    request,
                    BlockerKind::ActionRequired,
                    format!(
                        "session {session_id}'s submission conflicted; {} names the files and the \
                         rebase steps. Deleting the notice would hide the conflict, so resolve it \
                         and resubmit: aethyme broker submit --session {session_id}",
                        path.display()
                    ),
                    Vec::new(),
                    false,
                ))
            }
        }
    }
}
