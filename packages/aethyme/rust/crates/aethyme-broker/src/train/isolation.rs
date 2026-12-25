//! Narrowing a failure to the changes that cause it.

use super::*;

pub(super) fn incomplete_gate_names(outcomes: &[crate::gates::GateRunOutcome]) -> String {
    outcomes
        .iter()
        .filter(|outcome| train_gate_is_incomplete(outcome))
        .map(|outcome| format!("{} ({})", outcome.gate, outcome.status.as_str()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Narrow a known failure to a subset where removing any individual
/// session makes the observed failure disappear. A cross-half interaction
/// requires probing deletions, since neither half alone reproduces it.
pub(super) fn isolate_train_failure<T>(
    candidates: &[crate::store::VerifiedTrainSession],
    mut failure: T,
    mut probe: impl FnMut(&[crate::store::VerifiedTrainSession]) -> Result<Option<T>, BrokerOpError>,
) -> Result<(usize, T), BrokerOpError> {
    let _span = crate::phase_telemetry::span("train_bisect");
    let mut subset = candidates.to_vec();
    'minimize: while subset.len() > 1 {
        let midpoint = subset.len().div_ceil(2);
        if let Some(result) = probe(&subset[..midpoint])? {
            subset.truncate(midpoint);
            failure = result;
            continue;
        }
        if let Some(result) = probe(&subset[midpoint..])? {
            subset = subset.split_off(midpoint);
            failure = result;
            continue;
        }
        // At size two the two halves already cover every single deletion.
        if subset.len() > 2 {
            for index in (0..subset.len()).rev() {
                let mut reduced = subset.clone();
                reduced.remove(index);
                if let Some(result) = probe(&reduced)? {
                    subset = reduced;
                    failure = result;
                    continue 'minimize;
                }
            }
        }
        break;
    }

    let culprit = subset
        .last()
        .and_then(|last| {
            candidates
                .iter()
                .position(|item| item.session_id == last.session_id)
        })
        .ok_or_else(|| train_refused("train bisection lost its candidate session"))?;
    Ok((culprit, failure))
}
