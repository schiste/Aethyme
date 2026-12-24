//! Collecting recommendations from broker history.

use super::*;

pub(crate) fn inspect_history_recommendations(main_root: &Path) -> RecommendationInspection {
    let database = main_root.join(crate::BROKER_DB_RELPATH);
    match std::fs::symlink_metadata(&database) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => RecommendationInspection {
            state: "missing",
            reason: Some("broker history does not exist".into()),
            recommendations: Vec::new(),
        },
        Err(error) => RecommendationInspection {
            state: "inaccessible",
            reason: Some(error.to_string()),
            recommendations: Vec::new(),
        },
        Ok(metadata) if !metadata.is_file() => RecommendationInspection {
            state: "inaccessible",
            reason: Some("broker history path is not a regular file".into()),
            recommendations: Vec::new(),
        },
        Ok(_) => match crate::BrokerStore::open_current_read_only_in_repo(main_root)
            .and_then(|store| recommendations_from_store(&store))
        {
            Ok(recommendations) => RecommendationInspection {
                state: "ready",
                reason: None,
                recommendations,
            },
            Err(error) => RecommendationInspection {
                state: "inaccessible",
                reason: Some(error.to_string()),
                recommendations: Vec::new(),
            },
        },
    }
}

pub(crate) fn recommendations_from_store(
    store: &crate::BrokerStore,
) -> Result<Vec<MaintainerRecommendation>, crate::BrokerError> {
    let snapshot = recommendation_snapshot_from_store(store)?;
    let controls = store.advisories(true)?;
    Ok(snapshot
        .recommendations
        .into_iter()
        .filter(|recommendation| {
            let Some(control) = controls
                .iter()
                .find(|advisory| advisory.identity == recommendation.identity)
            else {
                return true;
            };
            if control.audience != AdvisoryAudience::Maintainer
                || control.producer != recommendation.producer
            {
                return true;
            }
            match control.resolution_state {
                crate::AdvisoryResolutionState::Outstanding => true,
                crate::AdvisoryResolutionState::Acknowledged
                | crate::AdvisoryResolutionState::Suppressed => {
                    control.evidence != recommendation.to_new_advisory().evidence
                }
                crate::AdvisoryResolutionState::Resolved => true,
            }
        })
        .collect())
}

pub(crate) fn recommendation_snapshot_from_store(
    store: &crate::BrokerStore,
) -> Result<RecommendationSnapshot, crate::BrokerError> {
    let merges = store.recent_merge_history(RECOMMENDATION_HISTORY_LIMIT)?;
    let gates = store.recent_gate_results_for_recommendations(RECOMMENDATION_GATE_HISTORY_LIMIT)?;
    let events = store.recent_events(RECOMMENDATION_GATE_HISTORY_LIMIT as i64, None)?;
    let leases = store.recent_leases_for_recommendations(RECOMMENDATION_HISTORY_LIMIT)?;
    let observed_at = merges
        .iter()
        .map(|entry| entry.updated_at)
        .chain(gates.iter().map(|result| result.created_at))
        .chain(events.iter().map(|event| event.ts))
        .chain(
            leases
                .iter()
                .flat_map(|lease| [Some(lease.created_at), lease.released_at])
                .flatten(),
        )
        .max()
        .unwrap_or_default();
    let mut recommendations = derive_conflict_recommendations(&merges);
    recommendations.extend(derive_gate_recommendations(&gates, &merges, &events));
    recommendations.extend(derive_isolation_resource_recommendations(
        &events,
        &gates,
        &leases,
        observed_at,
    ));
    recommendations.sort_by(|left, right| left.identity.cmp(&right.identity));
    let mut saturated_kinds = Vec::new();
    if merges.len() == RECOMMENDATION_HISTORY_LIMIT {
        saturated_kinds.push(RecommendationKind::RepeatedMergeConflict);
    }
    if gates.len() == RECOMMENDATION_GATE_HISTORY_LIMIT {
        saturated_kinds.extend([
            RecommendationKind::SessionPassMergedFail,
            RecommendationKind::RepeatedInfrastructureFailure,
            RecommendationKind::SlowGate,
            RecommendationKind::ResourceContention,
        ]);
    }
    if events
        .iter()
        .filter(|event| event.kind == crate::events::GATE_CACHE_BYPASSED)
        .count()
        == RECOMMENDATION_GATE_HISTORY_LIMIT
    {
        saturated_kinds.push(RecommendationKind::RepeatedCacheBypass);
    }
    if events
        .iter()
        .filter(|event| event.kind == crate::events::GUARD_OUT_OF_LEASE_WRITE)
        .count()
        == RECOMMENDATION_GATE_HISTORY_LIMIT
    {
        saturated_kinds.push(RecommendationKind::OutOfLeaseWrites);
    }
    if events
        .iter()
        .filter(|event| event.kind == crate::events::GUARD_UNTRACKED_ARTIFACT)
        .count()
        == RECOMMENDATION_GATE_HISTORY_LIMIT
    {
        saturated_kinds.push(RecommendationKind::UntrackedRuntimeArtifacts);
    }
    if leases.len() == RECOMMENDATION_HISTORY_LIMIT {
        saturated_kinds.push(RecommendationKind::LeaseExpiration);
    }
    Ok(RecommendationSnapshot {
        recommendations,
        saturated_kinds,
    })
}
