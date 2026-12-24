//! Recommendations from repeated conflicts.

use super::*;

/// Derive repeated-conflict recommendations from a newest-first bounded
/// merge window. Only the allowlisted `conflicts` string array is read from
/// details JSON; all other fields are ignored.
pub fn derive_conflict_recommendations(
    entries: &[MergeQueueEntry],
) -> Vec<MaintainerRecommendation> {
    let entries = &entries[..entries.len().min(RECOMMENDATION_HISTORY_LIMIT)];
    let mut paths = BTreeMap::<String, Vec<i64>>::new();
    for entry in entries {
        if entry.status != MergeStatus::Conflict {
            continue;
        }
        for path in conflict_paths(entry.details_json.as_deref()) {
            paths.entry(path).or_default().push(entry.id);
        }
    }

    paths
        .into_iter()
        .filter(|(_, ids)| ids.len() >= RECOMMENDATION_MIN_SAMPLES)
        .map(|(path, mut ids)| {
            ids.sort_unstable();
            let sample_count = ids.len();
            let identity = stable_identity(RecommendationKind::RepeatedMergeConflict, &path);
            MaintainerRecommendation {
                identity,
                audience: AdvisoryAudience::Maintainer,
                producer: AdvisoryProducer::ConflictHistory,
                kind: RecommendationKind::RepeatedMergeConflict,
                severity: AdvisorySeverity::Warning,
                confidence: RecommendationConfidence::High,
                sample_count,
                window_size: entries.len(),
                paths: vec![path],
                evidence: vec![
                    AdvisoryEvidence {
                        kind: "sample_count".into(),
                        summary: format!(
                            "{sample_count} conflicting submissions in the bounded history window"
                        ),
                    },
                    AdvisoryEvidence {
                        kind: "queue_entries".into(),
                        summary: ids
                            .iter()
                            .take(8)
                            .map(i64::to_string)
                            .collect::<Vec<_>>()
                            .join(","),
                    },
                ],
                remediation: "review ownership boundaries and split or sequence work on this path"
                    .into(),
            }
        })
        .collect()
}

fn conflict_paths(details: Option<&str>) -> Vec<String> {
    let Some(details) = details else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(details) else {
        return Vec::new();
    };
    let mut paths = value
        .get("conflicts")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .filter(|path| repository_relative(path))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    paths.sort();
    paths.dedup();
    paths.truncate(32);
    paths
}
