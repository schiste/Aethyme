//! Reading input and options.

use super::*;

/// Verified spans for the top `max_targets` Explore targets, each capped at
/// `max_lines_per_target` lines, plus how many ranked candidates were left
/// out. The same selection and span rules as `verify-targets`; only the line
/// budget differs (per target here, shared across targets there), so one
/// long first span cannot starve the second. Used by `explore --format brief`.
pub(crate) fn verify_top_targets(
    repo: &Path,
    explore: &serde_json::Value,
    max_targets: usize,
    max_lines_per_target: usize,
) -> (Vec<VerifiedTarget>, usize) {
    let candidates = dedupe_candidates(collect_candidates(explore));
    let candidate_count = candidates.len();
    let selected = select_candidates(explore, candidates, max_targets);
    let targets = selected
        .iter()
        .enumerate()
        .map(|(index, candidate)| {
            verify_candidate(repo, candidate, index + 1, max_lines_per_target)
        })
        .collect::<Vec<_>>();
    let omitted = candidate_count.saturating_sub(targets.len());
    (targets, omitted)
}

pub(super) fn collect_candidates(explore: &serde_json::Value) -> Vec<CandidateTarget> {
    let mut out = Vec::new();
    if let Some(subsystems) = explore.get("subsystems").and_then(|value| value.as_array()) {
        let subsystem_targets = subsystems
            .iter()
            .map(|subsystem| {
                subsystem
                    .get("top_verification_targets")
                    .and_then(|value| value.as_array())
            })
            .collect::<Vec<_>>();
        let max_targets_per_subsystem = subsystem_targets
            .iter()
            .filter_map(|targets| targets.map(Vec::len))
            .max()
            .unwrap_or(0);
        for target_index in 0..max_targets_per_subsystem {
            for (subsystem_index, targets) in subsystem_targets.iter().enumerate() {
                let Some(target) = targets.and_then(|targets| targets.get(target_index)) else {
                    continue;
                };
                if let Some(candidate) = candidate_from_target_value(
                    target,
                    format!(
                        "subsystems[{subsystem_index}].top_verification_targets[{target_index}]"
                    ),
                ) {
                    out.push(candidate);
                }
            }
        }
    }

    for key in ["answer", "navigation_hints"] {
        if let Some(items) = explore.get(key).and_then(|value| value.as_array()) {
            for (index, item) in items.iter().enumerate() {
                if let Some(candidate) =
                    candidate_from_target_value(item, format!("{key}[{index}]"))
                {
                    out.push(candidate);
                }
            }
        }
    }
    out
}

pub(super) fn select_candidates(
    explore: &serde_json::Value,
    mut candidates: Vec<CandidateTarget>,
    max_targets: usize,
) -> Vec<CandidateTarget> {
    // The source search ranks its files by the request's words already.
    // Counting the same words in each file's one-line reason only undoes that
    // order; the score below is for the mixed kinds of a graph answer.
    let ranked_by_search = |candidate: &CandidateTarget| candidate.kind == "source_file";
    if candidates.len() <= max_targets || candidates.iter().all(ranked_by_search) {
        candidates.truncate(max_targets);
        return candidates;
    }

    let request = request_text(explore);
    let mut ranked = candidates
        .into_iter()
        .enumerate()
        .map(|(index, candidate)| {
            let score = candidate_usefulness_score(&candidate, request);
            (index, score, candidate)
        })
        .collect::<Vec<_>>();

    let mut selected = Vec::new();
    let mut used = BTreeSet::new();
    ranked.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    for (_index, _score, candidate) in ranked {
        if selected.len() >= max_targets {
            break;
        }
        if used.insert(candidate_key(&candidate)) {
            selected.push(candidate);
        }
    }
    selected
}

#[cfg(test)]
#[test]
fn files_ranked_by_the_source_search_keep_their_order() {
    let answer = |kind: &str| {
        serde_json::json!({
            "request": {"raw": "retry delay backoff"},
            "navigation_hints": [
                {"kind": kind, "path": "src/a.rs", "reason": "best file"},
                {"kind": kind, "path": "src/b.rs", "reason": "second file"},
                {"kind": kind, "path": "src/c.rs", "reason": "retry delay backoff"},
            ],
        })
    };
    let selected = |kind| {
        let answer = answer(kind);
        select_candidates(&answer, collect_candidates(&answer), 2)
            .into_iter()
            .map(|candidate| candidate.path)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected("source_file"), ["src/a.rs", "src/b.rs"]);
    // Other kinds are still chosen by how useful they look.
    assert_eq!(selected("surface_path"), ["src/c.rs", "src/a.rs"]);
}
