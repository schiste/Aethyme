//! Aggregate gate history without copying per-run strings or records.
use super::*;

#[cfg(test)]
mod tests;

pub(super) fn summarize(
    history: &[GateObservation],
) -> (GateSummary, BTreeMap<String, GateSummary>) {
    let all = gate_summary(history);
    let summaries = by_name(history)
        .into_iter()
        .map(|(name, rows)| (name.to_owned(), gate_summary(rows)))
        .collect();
    (all, summaries)
}

fn by_name(history: &[GateObservation]) -> BTreeMap<&str, Vec<&GateObservation>> {
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for row in history {
        groups.entry(row.gate_name.as_str()).or_default().push(row);
    }
    groups
}

/// Fold gate observations into one summary.
fn gate_summary<'a>(observations: impl IntoIterator<Item = &'a GateObservation>) -> GateSummary {
    let mut execute = Vec::new();
    let mut wait = Vec::new();
    let mut first_output = Vec::new();
    let mut passed = 0u64;

    let mut runs = 0u64;
    for observation in observations {
        // The store reports a wait without an execution for a gate
        // stopped before spawn. Historical cancellation markers have neither.
        if matches!(observation.status, "error" | "cancelled")
            && observation.duration_ms.is_none()
            && observation.wait_duration_ms.is_some()
        {
            continue;
        }
        runs += 1;
        if observation.status == "pass" {
            passed += 1;
        }
        if let Some(duration) = observation.duration_ms {
            execute.push(duration);
        }
        if let Some(waited) = observation.wait_duration_ms {
            wait.push(waited);
        }
        if let Some(startup) = observation.first_output_ms {
            first_output.push(startup);
        }
    }

    GateSummary {
        runs,
        passed,
        cached: 0,
        cache_misses: 0,
        cache_hit_rate: None,
        pass_rate: (runs > 0).then_some(passed as f64 / runs as f64),
        execute_ms: DurationSummary::from_values(execute),
        wait_ms: DurationSummary::from_values(wait),
        first_output_ms: DurationSummary::from_values(first_output),
        cached_saved_ms: 0,
    }
}
