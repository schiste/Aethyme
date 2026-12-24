//! Applying outcome actions through a sink.

use super::{
    ActionKind, ActionOutcome, OutcomeAction, OutcomeSink, OutcomeState, fingerprint, render,
};
use crate::environments::spec::BudgetOutcomesSpec;
use std::collections::BTreeMap;

/// Carry out `actions` through `sink`. A state is marked open only after a
/// successful upsert and closed only after a successful resolve, so a
/// failure is retried on the next window.
pub fn apply(
    repository: &str,
    spec: &BudgetOutcomesSpec,
    actions: Vec<OutcomeAction>,
    states: &mut BTreeMap<String, OutcomeState>,
    sink: &mut dyn OutcomeSink,
) -> Vec<ActionOutcome> {
    let mut outcomes = Vec::new();
    for action in actions {
        let fingerprint = sink.fingerprint(repository, &action.metric);
        let (title, body) = render(&action);
        let result = match action.kind {
            ActionKind::Upsert => {
                sink.upsert(&action.metric, &fingerprint, &title, &body, &spec.labels)
            }
            ActionKind::Resolve => sink.resolve(&action.metric, &fingerprint, &body),
        };
        if result.is_ok()
            && let Some(state) = states.get_mut(&action.metric)
        {
            state.issue_open = action.kind == ActionKind::Upsert;
        }
        let (status, detail) = match result {
            Ok(detail) => ("done", detail),
            Err(detail) => ("failed", detail),
        };
        outcomes.push(ActionOutcome {
            action,
            fingerprint,
            status,
            detail,
        });
    }
    outcomes
}
