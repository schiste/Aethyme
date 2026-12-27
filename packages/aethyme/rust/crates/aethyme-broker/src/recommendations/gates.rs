//! Recommendations from gate history.

use super::*;

pub fn derive_gate_recommendations(
    results: &[GateResult],
    merges: &[MergeQueueEntry],
    events: &[Event],
) -> Vec<MaintainerRecommendation> {
    let results: Vec<&GateResult> = results
        .iter()
        .filter(|result| result.cleared_at.is_none())
        .take(RECOMMENDATION_GATE_HISTORY_LIMIT)
        .collect();
    let merge_trees = merges
        .iter()
        .filter_map(|entry| entry.merged_tree.as_deref())
        .collect::<BTreeSet<_>>();
    let mut by_gate = BTreeMap::<String, Vec<&GateResult>>::new();
    for &result in &results {
        by_gate
            .entry(result.gate_name.clone())
            .or_default()
            .push(result);
    }

    let mut recommendations = Vec::new();
    for (gate, samples) in by_gate {
        let safe_gate = safe_label(&gate);
        let merged_failures = samples
            .iter()
            .filter(|sample| {
                merge_trees.contains(sample.tree_hash.as_str())
                    && !matches!(sample.status, GateStatus::Pass | GateStatus::Cancelled)
            })
            .count();
        let session_passes = samples
            .iter()
            .filter(|sample| {
                !merge_trees.contains(sample.tree_hash.as_str())
                    && sample.status == GateStatus::Pass
            })
            .count();
        if merged_failures >= RECOMMENDATION_MIN_SAMPLES
            && session_passes >= RECOMMENDATION_MIN_SAMPLES
        {
            recommendations.push(gate_recommendation(
                RecommendationKind::SessionPassMergedFail,
                AdvisoryProducer::GateReliabilityHistory,
                &gate,
                merged_failures,
                results.len(),
                RecommendationConfidence::High,
                vec![
                    evidence("gate", &safe_gate),
                    evidence(
                        "session_passes",
                        &format!("{session_passes} passing session-tree runs"),
                    ),
                    evidence(
                        "merged_failures",
                        &format!("{merged_failures} failing merged-tree runs"),
                    ),
                ],
                "make the gate worktree-isolated and reproduce it against the merged tree",
            ));
        }

        let infrastructure_failures = samples
            .iter()
            .filter(|sample| {
                matches!(
                    sample.failure_class,
                    Some(
                        GateFailureClass::Environment
                            | GateFailureClass::ResourceContention
                            | GateFailureClass::Timeout
                    )
                )
            })
            .count();
        if infrastructure_failures >= RECOMMENDATION_MIN_SAMPLES {
            recommendations.push(gate_recommendation(
                RecommendationKind::RepeatedInfrastructureFailure,
                AdvisoryProducer::GateReliabilityHistory,
                &gate,
                infrastructure_failures,
                results.len(),
                RecommendationConfidence::High,
                vec![
                    evidence("gate", &safe_gate),
                    evidence(
                        "infrastructure_failures",
                        &format!("{infrastructure_failures} typed infrastructure failures"),
                    ),
                ],
                "separate infrastructure setup from test failures and review resource declarations",
            ));
        }

        let mut durations = samples
            .iter()
            .filter_map(|sample| sample.duration_ms)
            .filter(|duration| *duration >= 0)
            .collect::<Vec<_>>();
        if durations.len() >= RECOMMENDATION_DURATION_MIN_SAMPLES {
            durations.sort_unstable();
            let median = durations[(durations.len() - 1) / 2];
            let p95_index = ((durations.len() * 95).div_ceil(100)).saturating_sub(1);
            let p95 = durations[p95_index];
            if median >= RECOMMENDATION_SLOW_MEDIAN_MS || p95 >= RECOMMENDATION_SLOW_P95_MS {
                recommendations.push(gate_recommendation(
                    RecommendationKind::SlowGate,
                    AdvisoryProducer::GateReliabilityHistory,
                    &gate,
                    durations.len(),
                    results.len(),
                    RecommendationConfidence::High,
                    vec![
                        evidence("gate", &safe_gate),
                        evidence("duration_samples", &durations.len().to_string()),
                        evidence("median_ms", &median.to_string()),
                        evidence("p95_ms", &p95.to_string()),
                    ],
                    "split or narrow the gate while preserving repository validation semantics",
                ));
            }
        }
    }

    let mut bypasses = BTreeMap::<String, usize>::new();
    for event in events
        .iter()
        .take(RECOMMENDATION_GATE_HISTORY_LIMIT)
        .filter(|event| event.kind == crate::events::GATE_CACHE_BYPASSED)
    {
        if let Some(gate) = event
            .payload_json
            .as_deref()
            .and_then(|payload| serde_json::from_str::<serde_json::Value>(payload).ok())
            .and_then(|value| value.get("gate")?.as_str().map(str::to_owned))
        {
            *bypasses.entry(gate).or_default() += 1;
        }
    }
    for (gate, count) in bypasses {
        if count < RECOMMENDATION_MIN_SAMPLES {
            continue;
        }
        recommendations.push(gate_recommendation(
            RecommendationKind::RepeatedCacheBypass,
            AdvisoryProducer::GateReliabilityHistory,
            &gate,
            count,
            events.len().min(RECOMMENDATION_GATE_HISTORY_LIMIT),
            RecommendationConfidence::High,
            vec![
                evidence("gate", &safe_label(&gate)),
                evidence("cache_bypasses", &count.to_string()),
            ],
            "review why fresh execution is repeatedly required before changing cache policy",
        ));
    }
    recommendations.sort_by(|left, right| left.identity.cmp(&right.identity));
    recommendations
}

#[allow(clippy::too_many_arguments)]
pub(super) fn gate_recommendation(
    kind: RecommendationKind,
    producer: AdvisoryProducer,
    gate: &str,
    sample_count: usize,
    window_size: usize,
    confidence: RecommendationConfidence,
    evidence: Vec<AdvisoryEvidence>,
    remediation: &str,
) -> MaintainerRecommendation {
    MaintainerRecommendation {
        identity: stable_identity(kind, gate),
        audience: AdvisoryAudience::Maintainer,
        producer,
        kind,
        severity: AdvisorySeverity::Warning,
        confidence,
        sample_count,
        window_size,
        paths: Vec::new(),
        evidence,
        remediation: remediation.into(),
    }
}
