//! What a batch verification reports.

use super::*;

impl BatchVerification {
    pub(super) fn new(request: BatchRequest) -> Self {
        Self {
            state: "superseded",
            base: request.base,
            members: request.members,
            candidate: None,
            tree: None,
            conflicting_session: None,
            conflict_paths: Vec::new(),
            graph_advice: None,
            gates: Vec::new(),
        }
    }

    pub(crate) fn metric_details(&self) -> serde_json::Value {
        serde_json::json!({
            "state": self.state,
            "members": self.members.len(),
            "executed_gates": self.gates.iter().filter(|gate| !gate.cached).count(),
            "cached_gates": self.gates.iter().filter(|gate| gate.cached).count(),
            "executed_gate_ms": self.gates.iter().filter(|gate| !gate.cached).filter_map(|gate| gate.duration_ms).sum::<i64>(),
        })
    }
}

pub(super) fn batch_refusal(id: i64, reason: &str) -> BrokerOpError {
    BrokerOpError::UnsafeSubmissionPlan {
        session_id: id,
        reason: reason.into(),
    }
}
