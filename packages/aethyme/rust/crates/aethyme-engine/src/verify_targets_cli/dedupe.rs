//! Reading input and options.

use super::*;

/// Keep the first occurrence of each target, but inherit line references
/// from a later duplicate when the first has none: subsystem targets carry
/// no evidence, while the same target under `answer`/`navigation_hints`
/// carries the spans that anchor verification.
pub(super) fn dedupe_candidates(candidates: Vec<CandidateTarget>) -> Vec<CandidateTarget> {
    let mut positions = std::collections::BTreeMap::<String, usize>::new();
    let mut out: Vec<CandidateTarget> = Vec::new();
    for candidate in candidates {
        match positions.get(&candidate_key(&candidate)) {
            Some(&index) => {
                let kept = &mut out[index];
                if kept.line_refs.is_empty() {
                    kept.line_refs = candidate.line_refs;
                }
            }
            None => {
                positions.insert(candidate_key(&candidate), out.len());
                out.push(candidate);
            }
        }
    }
    out
}

pub(super) fn candidate_key(candidate: &CandidateTarget) -> String {
    format!("{}\u{1f}{}", candidate.path, candidate.target)
}

pub(super) fn candidate_search_text(candidate: &CandidateTarget) -> String {
    format!(
        "{} {} {} {} {}",
        candidate.source, candidate.kind, candidate.target, candidate.path, candidate.reason
    )
    .to_ascii_lowercase()
}
