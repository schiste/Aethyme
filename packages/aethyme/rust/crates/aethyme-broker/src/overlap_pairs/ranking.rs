//! Grouping and ranking pairs.

use super::*;

/// Group per-path overlaps into pairs, keeping each pair's paths sorted.
pub fn group_overlaps(overlaps: &[Overlap]) -> BTreeMap<PairKey, Vec<String>> {
    let mut pairs: BTreeMap<PairKey, BTreeSet<String>> = BTreeMap::new();
    for overlap in overlaps {
        pairs
            .entry((overlap.session_a, overlap.session_b))
            .or_default()
            .insert(overlap.path.clone());
    }
    pairs
        .into_iter()
        .map(|(key, paths)| (key, paths.into_iter().collect()))
        .collect()
}

/// Order findings for display: conflicting pairs first, then by size.
pub fn rank(pairs: &mut [OverlapPair]) {
    pairs.sort_by(|left, right| {
        right
            .severity
            .cmp(&left.severity)
            .then_with(|| {
                right
                    .conflicting_paths
                    .len()
                    .cmp(&left.conflicting_paths.len())
            })
            .then_with(|| right.paths_count.cmp(&left.paths_count))
            .then_with(|| (left.session_a, left.session_b).cmp(&(right.session_a, right.session_b)))
    });
}

pub(super) fn build_pair(
    key: PairKey,
    paths: &[String],
    cached: Option<&CachedPair>,
) -> OverlapPair {
    let (severity, conflicting, classified, reason) = match cached {
        Some(entry) if entry.classified => (
            entry.severity.unwrap_or(OverlapSeverity::Low),
            entry
                .conflicting_paths
                .iter()
                .filter(|path| paths.contains(path))
                .cloned()
                .collect::<Vec<_>>(),
            true,
            entry.reason.clone(),
        ),
        Some(entry) => (
            OverlapSeverity::Low,
            Vec::new(),
            false,
            entry.reason.clone(),
        ),
        None => (
            OverlapSeverity::Low,
            Vec::new(),
            false,
            "not classified yet; the next lease refresh classifies it".into(),
        ),
    };
    let mut sample: Vec<String> = conflicting
        .iter()
        .take(OVERLAP_SAMPLE_PATHS)
        .cloned()
        .collect();
    for path in paths {
        if sample.len() >= OVERLAP_SAMPLE_PATHS {
            break;
        }
        if !sample.contains(path) {
            sample.push(path.clone());
        }
    }
    OverlapPair {
        session_a: key.0,
        session_b: key.1,
        severity: if conflicting.is_empty() {
            OverlapSeverity::Low
        } else {
            severity
        },
        paths_count: paths.len(),
        conflicting_paths: conflicting,
        sample_paths: sample,
        classified,
        reason,
    }
}
