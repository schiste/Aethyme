//! Progress and metrics of the early gate run.

use super::*;

impl EarlyVerification {
    pub(crate) fn state(&self) -> &'static str {
        self.state
    }

    pub(crate) fn metric_details(&self) -> serde_json::Value {
        serde_json::json!({
            "state": self.state,
            "executed_gates": self.gates.iter().filter(|gate| !gate.cached && gate.duration_ms.is_some_and(|ms| ms > 0)).count(),
            "cached_gates": self.gates.iter().filter(|gate| gate.cached).count(),
            "cancelled_gates": self.gates.iter().filter(|gate| gate.status == crate::GateStatus::Cancelled).count(),
            "executed_gate_ms": self.gates.iter().filter(|gate| !gate.cached).filter_map(|gate| gate.duration_ms).sum::<i64>(),
        })
    }

    pub(super) fn skipped(state: &'static str) -> Self {
        Self {
            state,
            gates: Vec::new(),
        }
    }
}
