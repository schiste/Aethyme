//! Reading input and options.

use super::*;

pub(super) fn candidate_usefulness_score(candidate: &CandidateTarget, request: &str) -> i32 {
    let text = candidate_search_text(candidate);
    let mut score = match candidate.kind.as_str() {
        "source_text_file" => 260,
        "entrypoint" => 230,
        "credential_flow" => 220,
        "surface_path" => 160,
        "behavior_test" => 70,
        _ => 100,
    };
    if candidate.source.starts_with("answer[") {
        score += 120;
    }
    if candidate.source.starts_with("subsystems[") {
        score += 70;
    }
    if candidate.path.contains("/tests/") || candidate.path.starts_with("tests/") {
        score -= 90;
    }
    if !request.is_empty() {
        for term in request_terms(request) {
            if text.contains(&term) {
                score += 12;
            }
        }
    }
    score
}

pub(super) fn candidate_from_target_value(
    value: &serde_json::Value,
    source: String,
) -> Option<CandidateTarget> {
    let path = value.get("path").and_then(|path| path.as_str())?;
    if path.trim().is_empty() {
        return None;
    }
    Some(CandidateTarget {
        source,
        kind: value
            .get("kind")
            .and_then(|kind| kind.as_str())
            .unwrap_or("target")
            .to_string(),
        target: value
            .get("target")
            .and_then(|target| target.as_str())
            .unwrap_or(path)
            .to_string(),
        path: path.to_string(),
        reason: value
            .get("reason")
            .and_then(|reason| reason.as_str())
            .unwrap_or("")
            .to_string(),
        line_refs: line_refs_from_value(value),
    })
}

fn line_refs_from_value(value: &serde_json::Value) -> Vec<usize> {
    value
        .get("evidence")
        .and_then(|evidence| evidence.get("line_refs"))
        .and_then(|refs| refs.as_array())
        .map(|refs| {
            refs.iter()
                .filter_map(|line_ref| {
                    line_ref
                        .get("line")
                        .and_then(|line| line.as_u64())
                        .map(|line| line as usize)
                })
                .collect()
        })
        .unwrap_or_default()
}
