//! Advice on overlapping sessions and retention settings.

use super::*;

/// One advice row per session pair whose edits would conflict when merged.
/// Pairs that merge cleanly stay in `overlap_pairs` and produce no advice.
/// Path leases never refuse an edit or a submit, so this is information
/// (`info`), not a warning; `reason` stays `overlap_conflict` for consumers
/// that keyed on it (the id was `lease.overlap-conflict` until 2026-11-26).
pub(in super::super) fn overlap_pair_advice(pairs: &[crate::OverlapPair]) -> Vec<StatusAdvice> {
    pairs
        .iter()
        .filter(|pair| pair.severity == crate::OverlapSeverity::High)
        .map(|pair| StatusAdvice {
            id: "paths.merge-conflict-risk",
            severity: StatusAdviceSeverity::Info,
            reason: "overlap_conflict",
            summary: format!(
                "sessions {} and {} changed the same lines in {} path(s); merging the second may need a rebase (informational: path leases never block edits or submit)",
                pair.session_a,
                pair.session_b,
                pair.conflicting_paths.len()
            ),
            session_id: Some(pair.session_a),
            queue_entry_id: None,
            evidence: pair
                .conflicting_paths
                .iter()
                .take(crate::overlap_pairs::OVERLAP_SAMPLE_PATHS)
                .cloned()
                .collect(),
            commands: vec!["aethyme broker advanced leases --json".into()],
        })
        .collect()
}

pub(in super::super) fn retention_config_advice(
    status: &RetentionConfigStatus,
) -> Option<StatusAdvice> {
    if status.is_healthy() {
        return None;
    }

    let mut evidence = status
        .warnings
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    let (severity, reason, summary, command) = if let Some(error) = &status.error {
        evidence.insert(0, format!("broker.toml: {error}"));
        (
            StatusAdviceSeverity::Warning,
            "retention_config_invalid",
            "retention configuration could not be loaded; status is using conservative defaults and reclamation commands remain blocked".into(),
            "edit .aethyme/broker.toml to fix the named field, then run aethyme broker gc plan",
        )
    } else {
        let count = status.warnings.len();
        (
            StatusAdviceSeverity::Warning,
            "retention_config_unknown_fields",
            format!(
                "retention configuration ignored {count} unknown {}; known retention settings remain active",
                plural_word(count, "field", "fields")
            ),
            "edit .aethyme/broker.toml to remove or correct the named field(s)",
        )
    };

    Some(StatusAdvice {
        id: "retention.config",
        severity,
        reason,
        summary,
        session_id: None,
        queue_entry_id: None,
        evidence,
        commands: vec![command.into()],
    })
}
