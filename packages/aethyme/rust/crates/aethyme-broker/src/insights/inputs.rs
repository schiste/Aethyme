//! Turning stored rows into report input.

use super::*;

impl From<InsightGateRow> for GateObservation {
    fn from(row: InsightGateRow) -> Self {
        Self {
            gate_name: row.gate_name,
            status: row.status,
            duration_ms: row.duration_ms,
            wait_duration_ms: row.wait_duration_ms,
            first_output_ms: row.first_output_ms,
            failure_class: row.failure_class,
        }
    }
}

/// The stage times a fold produced, as the `InsightsInput` wants them.
pub fn stage_map(
    folded: &FoldedEvents,
    pull_requests: &[PullRequestObservation],
) -> BTreeMap<i64, BTreeMap<Stage, i64>> {
    let mut stages = folded.stages.clone();
    // Pull request milestones are keyed by pull request, not by session, so
    // they are folded back onto every session that owns one. A pull request
    // linked to two sessions gives both the same milestone: the pull request
    // opened once.
    for observation in pull_requests {
        for session_id in &observation.session_ids {
            let entry = stages.entry(*session_id).or_default();
            if let Some(opened) = observation.opened_at {
                entry
                    .entry(Stage::PullRequestOpened)
                    .and_modify(|existing| *existing = (*existing).min(opened))
                    .or_insert(opened);
            }
            if let Some(merged) = observation.merged_at {
                entry
                    .entry(Stage::PullRequestMerged)
                    .and_modify(|existing| *existing = (*existing).min(merged))
                    .or_insert(merged);
            }
        }
    }
    stages
}
