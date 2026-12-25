//! Phase timings of the submit in this process.

use super::*;

pub(crate) fn take_phase_timings() -> Option<std::collections::BTreeMap<String, u64>> {
    COMPLETED_PHASE_TIMINGS.with(|timings| timings.borrow_mut().take())
}

fn phase_key(phase: &str) -> &'static str {
    match phase {
        "starting" => "starting",
        PHASE_CONTENT_CHECK => "content_check",
        "auditing lease ownership" => "ownership",
        "planning the submission" => "planning",
        "simulating the merge" => "merge_simulation",
        PHASE_WAITING_FOR_SLOT => "verification_slot_wait",
        PHASE_VERIFYING => "verification_setup",
        "checking graph and selecting gates" => "graph_and_gate_selection",
        "executing gates" => "gate_execution",
        "recording the verdict" => "verdict",
        _ => "other",
    }
}

pub(super) fn add_phase_duration(
    timings: &mut std::collections::BTreeMap<String, u64>,
    phase: &str,
    elapsed: Duration,
) {
    let duration = elapsed.as_millis().min(u128::from(u64::MAX)) as u64;
    let total = timings.entry(phase_key(phase).to_string()).or_default();
    *total = total.saturating_add(duration);
}
