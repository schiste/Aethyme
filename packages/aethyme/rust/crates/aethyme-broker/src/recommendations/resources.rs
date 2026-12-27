//! Recommendations about isolation and resources.

use super::*;

pub fn derive_isolation_resource_recommendations(
    events: &[Event],
    results: &[GateResult],
    leases: &[Lease],
    snapshot_time_ms: i64,
) -> Vec<MaintainerRecommendation> {
    let events = &events[..events.len().min(RECOMMENDATION_GATE_HISTORY_LIMIT)];
    let mut recommendations = Vec::new();
    recommendations.extend(path_event_recommendations(
        events,
        crate::events::GUARD_OUT_OF_LEASE_WRITE,
        RecommendationKind::OutOfLeaseWrites,
        AdvisoryProducer::IsolationHistory,
        "declare exact planned paths before broad rewrite commands",
    ));
    recommendations.extend(path_event_recommendations(
        events,
        crate::events::GUARD_UNTRACKED_ARTIFACT,
        RecommendationKind::UntrackedRuntimeArtifacts,
        AdvisoryProducer::IsolationHistory,
        "redirect runtime output into ignored per-worker paths or declare generated ownership",
    ));

    let mut contention = BTreeMap::<String, usize>::new();
    for result in results.iter().take(RECOMMENDATION_GATE_HISTORY_LIMIT) {
        if result.failure_class == Some(GateFailureClass::ResourceContention) {
            *contention.entry(result.gate_name.clone()).or_default() += 1;
        }
    }
    for (gate, count) in contention {
        if count >= RECOMMENDATION_MIN_SAMPLES {
            recommendations.push(gate_recommendation(
                RecommendationKind::ResourceContention,
                AdvisoryProducer::ResourceHistory,
                &gate,
                count,
                results.len().min(RECOMMENDATION_GATE_HISTORY_LIMIT),
                RecommendationConfidence::High,
                vec![
                    evidence("gate", &safe_label(&gate)),
                    evidence("resource_contention_failures", &count.to_string()),
                ],
                "review resource capacity, wait policy, and per-worker isolation",
            ));
        }
    }

    let mut expired = BTreeMap::<String, usize>::new();
    for lease in leases.iter().take(RECOMMENDATION_HISTORY_LIMIT) {
        if lease
            .expires_at
            .is_some_and(|expiry| expiry <= snapshot_time_ms)
            && repository_relative(&lease.path)
        {
            *expired.entry(lease.path.clone()).or_default() += 1;
        }
    }
    for (path, count) in expired {
        if count < RECOMMENDATION_MIN_SAMPLES {
            continue;
        }
        recommendations.push(MaintainerRecommendation {
            identity: stable_identity(RecommendationKind::LeaseExpiration, &path),
            audience: AdvisoryAudience::Maintainer,
            producer: AdvisoryProducer::ResourceHistory,
            kind: RecommendationKind::LeaseExpiration,
            severity: AdvisorySeverity::Warning,
            confidence: RecommendationConfidence::High,
            sample_count: count,
            window_size: leases.len().min(RECOMMENDATION_HISTORY_LIMIT),
            paths: vec![path],
            evidence: vec![evidence("expired_leases", &count.to_string())],
            remediation:
                "increase or heartbeat the lease only if the owning work routinely remains active"
                    .into(),
        });
    }

    recommendations.sort_by(|left, right| left.identity.cmp(&right.identity));
    recommendations
}

fn path_event_recommendations(
    events: &[Event],
    event_kind: &str,
    kind: RecommendationKind,
    producer: AdvisoryProducer,
    remediation: &str,
) -> Vec<MaintainerRecommendation> {
    let mut occurrences = BTreeMap::<String, usize>::new();
    for event in events.iter().filter(|event| event.kind == event_kind) {
        let paths = event
            .payload_json
            .as_deref()
            .and_then(|payload| serde_json::from_str::<serde_json::Value>(payload).ok())
            .and_then(|value| value.get("paths")?.as_array().cloned())
            .unwrap_or_default();
        for path in paths
            .iter()
            .filter_map(serde_json::Value::as_str)
            .filter(|path| repository_relative(path))
        {
            *occurrences.entry(path.to_owned()).or_default() += 1;
        }
    }
    occurrences
        .into_iter()
        .filter(|(_, count)| *count >= RECOMMENDATION_MIN_SAMPLES)
        .map(|(path, count)| MaintainerRecommendation {
            identity: stable_identity(kind, &path),
            audience: AdvisoryAudience::Maintainer,
            producer,
            kind,
            severity: AdvisorySeverity::Warning,
            confidence: RecommendationConfidence::High,
            sample_count: count,
            window_size: events.len(),
            paths: vec![path],
            evidence: vec![evidence("occurrences", &count.to_string())],
            remediation: remediation.into(),
        })
        .collect()
}
