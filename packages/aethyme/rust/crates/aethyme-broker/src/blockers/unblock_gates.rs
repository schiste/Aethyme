//! Resolving gate cache and pidfile blockers.

use super::*;

impl Broker {
    pub(super) fn unblock_gate_cache(
        &mut self,
        request: &UnblockRequest,
        gate: &str,
        tree: &str,
    ) -> Result<UnblockOutcome, BrokerOpError> {
        let Some(reason) = request
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
        else {
            return Ok(refuse(
                request,
                BlockerKind::GateCache,
                "invalidating a verdict is an audited operator action; say why the verdict was \
                 not the code's fault"
                    .into(),
                vec!["--reason <text>".into()],
                false,
            ));
        };
        if let Some(running) = gate_pidfiles(self.main_root()).into_iter().find(|pidfile| {
            pidfile.gate == gate
                && pidfile.tree.as_deref() == Some(tree)
                && pidfile.pid.is_some_and(process_alive)
        }) {
            return Ok(refuse(
                request,
                BlockerKind::GateCache,
                format!(
                    "session {} is gating {gate} on this tree right now; wait for it to finish",
                    running.session_id
                ),
                Vec::new(),
                false,
            ));
        }
        let cleared = self
            .store()
            .clear_cached_test_failures(gate, tree, reason)?;
        if cleared.is_empty() {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "no cached failing verdict for gate {gate} on tree {tree}; nothing to clear"
                ),
            });
        }
        self.record_cleared(
            request,
            BlockerKind::GateCache,
            serde_json::json!({
                "gate_name": gate,
                "tree_hash": tree,
                "removed_gate_result_ids": cleared,
                "operator_reason": reason,
            }),
        )?;
        Ok(UnblockOutcome::Cleared(UnblockReport {
            id: request.id.clone(),
            kind: BlockerKind::GateCache,
            cleared: true,
            still_blocked_by: Vec::new(),
            action: format!(
                "marked {} cached failing {} as cleared for gate {gate} on tree {}; the next run executes \
                 the gate",
                cleared.len(),
                if cleared.len() == 1 {
                    "verdict"
                } else {
                    "verdicts"
                },
                short(tree)
            ),
        }))
    }

    pub(super) fn unblock_pidfile(
        &mut self,
        request: &UnblockRequest,
        session_id: i64,
        gate: &str,
    ) -> Result<UnblockOutcome, BrokerOpError> {
        let pidfile = gate_pidfiles(self.main_root())
            .into_iter()
            .find(|pidfile| pidfile.session_id == session_id && pidfile.gate == gate)
            .ok_or_else(|| BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "no pidfile for session {session_id} gate {gate}; nothing to clear"
                ),
            })?;
        if let Some(pid) = pidfile.pid.filter(|pid| process_alive(*pid)) {
            return Ok(refuse(
                request,
                BlockerKind::Pidfile,
                format!("gate {gate} is still running as pid {pid}; the pidfile is live"),
                Vec::new(),
                false,
            ));
        }
        std::fs::remove_file(&pidfile.path).map_err(|source| BrokerOpError::OperationIo {
            path: pidfile.path.clone(),
            source,
        })?;
        self.record_cleared(
            request,
            BlockerKind::Pidfile,
            serde_json::json!({ "gate_name": gate, "pid": pidfile.pid }),
        )?;
        Ok(UnblockOutcome::Cleared(UnblockReport {
            id: request.id.clone(),
            kind: BlockerKind::Pidfile,
            cleared: true,
            still_blocked_by: Vec::new(),
            action: format!("removed stale pidfile {}", pidfile.path.display()),
        }))
    }
}
