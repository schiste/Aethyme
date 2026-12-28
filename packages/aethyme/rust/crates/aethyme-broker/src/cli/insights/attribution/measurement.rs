use super::*;
use crate::insights::{DurationSummary, InsightsInput, Stage, Window, turn};
use crate::types::Event;

#[derive(Default, Serialize)]
pub(super) struct Measurement {
    sessions: u64,
    sessions_with_signals: u64,
    signal_only: u64,
    missing_signals: u64,
    stages: BTreeMap<&'static str, u64>,
    time_to_land_ms: DurationSummary,
    censored: u64,
    turn_receipts: u64,
    duplicate_receipts: u64,
    join_failures: u64,
    attributed: Usage,
    unallocated: Usage,
    unallocated_share: Option<f64>,
    pub(super) outcomes: BTreeMap<&'static str, u64>,
    #[serde(skip)]
    pub(super) closed: BTreeMap<TaskKey, i64>,
}

#[derive(Default, Serialize)]
struct Metric {
    samples: u64,
    total: Option<u64>,
}

#[derive(Default, Serialize)]
struct Usage {
    turns: u64,
    input_tokens: Metric,
    output_tokens: Metric,
    cached_tokens: Metric,
    observed_micro_usd: Metric,
    estimated_micro_usd: Metric,
}

impl Usage {
    fn add(&mut self, receipt: &turn::Turn) {
        self.turns += 1;
        for (metric, value) in [
            (&mut self.input_tokens, receipt.input_tokens),
            (&mut self.output_tokens, receipt.output_tokens),
            (&mut self.cached_tokens, receipt.cached_tokens),
            (&mut self.observed_micro_usd, receipt.observed_micro_usd),
            (&mut self.estimated_micro_usd, receipt.estimated_micro_usd),
        ] {
            if let Some(value) = value {
                metric.samples += 1;
                metric.total = Some(metric.total.unwrap_or_default().saturating_add(value));
            }
        }
    }
}

impl Measurement {
    pub(super) fn collect(
        input: &InsightsInput,
        events: &[Event],
        windows: &TaskWindows,
        window: Window,
    ) -> Self {
        let mut report = Self::default();
        let mut landed = Vec::new();
        let admits = |ts| ts >= window.from_ms && ts < window.until_ms;
        for row in &input.sessions {
            if let Some(at) = row.closed_at
                && let Some(key) = windows.at(row.session_id, at)
            {
                report.closed.insert(key, at);
            }
            if !admits(row.created_at) {
                continue;
            }
            report.sessions += 1;
            report.sessions_with_signals += u64::from(row.signals > 0);
            report.signal_only += u64::from(row.signals > 0 && row.active_ms.is_none());
            report.missing_signals += u64::from(row.signals == 0);
            let times = input.stage_times.get(&row.session_id);
            for stage in Stage::ORDER {
                let observed = times
                    .and_then(|m| m.get(&stage))
                    .is_some_and(|at| admits(*at));
                *report.stages.entry(stage.as_str()).or_default() += u64::from(observed);
            }
            let at = [Stage::Landed, Stage::PullRequestMerged]
                .into_iter()
                .filter_map(|stage| times?.get(&stage).copied())
                .filter(|at| admits(*at) && *at >= row.created_at)
                .min();
            if let Some(at) = at {
                let duration = at.saturating_sub(row.created_at);
                report.time_to_land_ms.push(duration);
                landed.push(duration);
            } else {
                report.censored += 1;
            }
        }
        report.time_to_land_ms.finish(landed);
        let mut attempts = BTreeSet::new();
        for event in events.iter().filter(|e| e.ts < window.until_ms) {
            let key = event.session_id.and_then(|id| windows.at(id, event.ts));
            if event.kind == "session.closed"
                && let Some(key) = key
            {
                report
                    .closed
                    .entry(key)
                    .and_modify(|at| *at = (*at).min(event.ts))
                    .or_insert(event.ts);
            }
            if event.kind != turn::EVENT || !admits(event.ts) {
                continue;
            }
            report.turn_receipts += 1;
            let Some(turn) = event
                .payload_json
                .as_deref()
                .and_then(|s| serde_json::from_str::<turn::Turn>(s).ok())
            else {
                report.join_failures += 1;
                continue;
            };
            let owned =
                key.is_some_and(|k| report.closed.get(&k).is_none_or(|end| event.ts <= *end));
            if let Some(attempt) = &turn.attempt
                && !attempts.insert(attempt.clone())
            {
                report.duplicate_receipts += 1;
                continue;
            }
            if owned && turn.attempt.is_some() && turn.revision.is_some() {
                report.attributed.add(&turn);
            } else {
                report.join_failures += 1;
                report.unallocated.add(&turn);
            }
        }
        let total = report.attributed.turns + report.unallocated.turns;
        report.unallocated_share =
            (total > 0).then_some(report.unallocated.turns as f64 / total as f64);
        report
    }
}

impl Record {
    pub(super) fn terminal(&self) -> &'static str {
        match (
            self.outcome.as_str(),
            self.outcome_reason.as_deref(),
            self.hook_delivery.as_deref(),
        ) {
            (_, _, Some("output_error")) | (_, Some("lost_response" | "response_lost"), _) => {
                "lost_response"
            }
            ("refused", _, _) | (_, _, Some("denied")) => "tool_refusal",
            (_, Some(reason), _) if reason.ends_with("_timed_out") || reason == "timeout" => {
                "timeout"
            }
            ("environment_failure", _, _) => "environment_failure",
            ("failed", Some("git_git" | "child_failed" | "failed_child"), _) => "failed_child",
            ("succeeded", _, Some("unavailable")) => "unknown",
            ("succeeded", _, _) => "confirmed_success",
            ("failed", _, _) => "failed",
            _ => "unknown",
        }
    }
}

#[cfg(test)]
mod tests;
