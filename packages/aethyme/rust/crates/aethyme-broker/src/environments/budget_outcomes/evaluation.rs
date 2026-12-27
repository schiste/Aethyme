//! Judging metric reports against the outcome thresholds.

use super::{ActionKind, MIN_FAILURE_RATE_RUNS, OutcomeAction, OutcomeState};
use crate::environments::budgets::MetricReport;
use crate::environments::spec::BudgetOutcomesSpec;
use std::collections::BTreeMap;

fn breach(spec: &BudgetOutcomesSpec, report: &MetricReport) -> Option<&'static str> {
    if report.status == "over" {
        return Some("over");
    }
    let runs = report.count + report.failures;
    let pct = spec.failure_rate_pct?;
    (runs >= MIN_FAILURE_RATE_RUNS && report.failures * 100 > pct as usize * runs)
        .then_some("failure_rate")
}

/// Advance every budgeted metric that has a new window, returning the new
/// states and the issue writes they call for. A metric whose head did not
/// move is left as it was.
pub fn evaluate(
    spec: &BudgetOutcomesSpec,
    reports: &[MetricReport],
    heads: &BTreeMap<String, i64>,
    states: &BTreeMap<String, OutcomeState>,
) -> (BTreeMap<String, OutcomeState>, Vec<OutcomeAction>) {
    let mut updated = BTreeMap::new();
    let mut actions = Vec::new();
    for report in reports.iter().filter(|r| r.budget.is_some()) {
        let Some(&head) = heads.get(&report.metric) else {
            continue;
        };
        let previous = states.get(&report.metric).cloned().unwrap_or_default();
        if head == previous.head {
            continue;
        }
        let mut state = OutcomeState {
            head,
            ..previous.clone()
        };
        match breach(spec, report) {
            Some(reason) => {
                state.consecutive = previous.consecutive.saturating_add(1);
                if state.consecutive >= spec.windows.max(1) {
                    actions.push(OutcomeAction {
                        kind: ActionKind::Upsert,
                        metric: report.metric.clone(),
                        reason,
                        consecutive: state.consecutive,
                        report: report.clone(),
                    });
                }
            }
            None => {
                if report.status != "watch" {
                    state.consecutive = 0;
                }
                if report.status == "ok" && previous.issue_open {
                    actions.push(OutcomeAction {
                        kind: ActionKind::Resolve,
                        metric: report.metric.clone(),
                        reason: "recovered",
                        consecutive: 0,
                        report: report.clone(),
                    });
                }
            }
        }
        updated.insert(report.metric.clone(), state);
    }
    (updated, actions)
}
