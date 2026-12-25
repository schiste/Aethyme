//! Bounded paths and blocker summaries.

use super::*;

pub(in super::super) fn bounded_artifact_diagnostic_path(path: &str) -> String {
    path.chars()
        .take(ARTIFACT_SWEEP_DIAGNOSTIC_PATH_MAX_CHARS)
        .collect()
}

pub(in super::super) fn summarize_artifact_sweep_blockers(
    blocked: &[BlockedInterruptedPath],
) -> ArtifactSweepBlockerSummary {
    let mut by_reason = BTreeMap::new();
    for blocker in blocked {
        *by_reason.entry(blocker.reason.to_string()).or_insert(0) += 1;
    }
    let example_limit = ARTIFACT_SWEEP_BLOCKED_DIAGNOSTICS_MAX.saturating_sub(1);
    let examples = blocked
        .iter()
        .take(example_limit)
        .map(|blocker| ArtifactSweepBlockerExample {
            path: blocker
                .path
                .as_deref()
                .map(bounded_artifact_diagnostic_path),
            reason: blocker.reason.to_string(),
        })
        .collect::<Vec<_>>();
    ArtifactSweepBlockerSummary {
        total: blocked.len(),
        by_reason,
        omitted_examples: blocked.len().saturating_sub(examples.len()),
        examples,
    }
}
