//! Adding up what each task cost.

use super::*;

#[derive(Default, Serialize)]
pub(super) struct Costs {
    pub(super) commands: u64,
    pub(super) wall_ms: u64,
    pub(super) child_command_ms: u64,
    pub(super) queue_wait_ms: u64,
    pub(super) broker_and_unattributed_ms: u64,
    pub(super) output_bytes: u64,
    pub(super) retries: u64,
    pub(super) outcomes: BTreeMap<String, u64>,
    pub(super) conflicts_detected: u64,
    pub(super) conflicts_resolved: u64,
    pub(super) reported_duplicate_work_avoided: u64,
    pub(super) gate_cache_hits: u64,
    pub(super) gate_execution_ms_avoided: u64,
    pub(super) shared_gate_verdicts: u64,
    pub(super) shared_gate_wait_ms: u64,
}

#[derive(Deserialize)]
pub(super) struct Record {
    pub(super) ts: i64,
    pub(super) session_id: Option<i64>,
    pub(super) duration_ms: u64,
    pub(super) output_bytes: u64,
    pub(super) outcome: String,
    pub(super) outcome_reason: Option<String>,
    pub(super) hook_delivery: Option<String>,
    pub(super) attribution: Attribution,
}

#[derive(Deserialize)]
pub(super) struct Attribution {
    pub(super) child_command_ms: u64,
    pub(super) queue_wait_ms: u64,
    pub(super) broker_and_unattributed_ms: u64,
    pub(super) retries: u64,
}

impl Costs {
    pub(super) fn add_record(&mut self, row: Record) {
        self.commands += 1;
        self.wall_ms += row.duration_ms;
        self.child_command_ms += row.attribution.child_command_ms;
        self.queue_wait_ms += row.attribution.queue_wait_ms;
        self.broker_and_unattributed_ms += row.attribution.broker_and_unattributed_ms;
        self.output_bytes += row.output_bytes;
        self.retries += row.attribution.retries;
        if matches!(
            row.outcome.as_str(),
            "succeeded" | "outcome_unknown" | "refused" | "environment_failure" | "failed"
        ) {
            *self.outcomes.entry(row.outcome).or_default() += 1;
        }
    }

    pub(super) fn add_gate_hit(&mut self, event: &crate::types::Event) {
        self.gate_cache_hits += 1;
        let Some(payload) = event
            .payload_json
            .as_deref()
            .and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok())
        else {
            return;
        };
        self.gate_execution_ms_avoided += payload["saved_ms"].as_u64().unwrap_or_default();
        if let Some(wait_ms) = payload["shared_wait_ms"].as_u64() {
            self.shared_gate_verdicts += 1;
            self.shared_gate_wait_ms += wait_ms;
        }
    }

    pub(super) fn add(&mut self, item: &Self) {
        self.commands += item.commands;
        self.wall_ms += item.wall_ms;
        self.child_command_ms += item.child_command_ms;
        self.queue_wait_ms += item.queue_wait_ms;
        self.broker_and_unattributed_ms += item.broker_and_unattributed_ms;
        self.output_bytes += item.output_bytes;
        self.retries += item.retries;
        self.conflicts_detected += item.conflicts_detected;
        self.conflicts_resolved += item.conflicts_resolved;
        self.reported_duplicate_work_avoided += item.reported_duplicate_work_avoided;
        self.gate_cache_hits += item.gate_cache_hits;
        self.gate_execution_ms_avoided += item.gate_execution_ms_avoided;
        self.shared_gate_verdicts += item.shared_gate_verdicts;
        self.shared_gate_wait_ms += item.shared_gate_wait_ms;
        for (outcome, count) in &item.outcomes {
            *self.outcomes.entry(outcome.clone()).or_default() += count;
        }
    }
}
