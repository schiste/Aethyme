//! Reading input and options.

use super::*;

pub(super) fn verify_candidate(
    repo: &Path,
    candidate: &CandidateTarget,
    rank: usize,
    max_lines: usize,
) -> VerifiedTarget {
    let Some(full_path) = resolve_repo_path(repo, &candidate.path) else {
        return unresolved_target(
            candidate,
            rank,
            "target path is outside the repo, generated, or missing".to_string(),
        );
    };
    let Ok(content) = fs::read_to_string(&full_path) else {
        return unresolved_target(
            candidate,
            rank,
            "target file is not valid UTF-8".to_string(),
        );
    };
    let lines = content.lines().map(str::to_string).collect::<Vec<_>>();
    if lines.is_empty() {
        return unresolved_target(candidate, rank, "target file is empty".to_string());
    }

    let terms = verification_terms(candidate);
    let anchor = candidate
        .line_refs
        .iter()
        .find_map(|line| line.checked_sub(1))
        .filter(|index| *index < lines.len())
        .or_else(|| best_anchor_line(&lines, &terms));
    let Some(anchor) = anchor else {
        return unresolved_target(
            candidate,
            rank,
            "no source line matched the target label or request terms".to_string(),
        );
    };

    let (start, end) = span_for_anchor(&lines, anchor, &candidate.path, max_lines);
    let span_lines = (start..end)
        .map(|index| SourceLine {
            line: index + 1,
            text: lines[index].clone(),
        })
        .collect::<Vec<_>>();
    let matched_terms = matched_terms_in_span(&span_lines, &terms);
    VerifiedTarget {
        rank,
        source: candidate.source.clone(),
        kind: candidate.kind.clone(),
        target: candidate.target.clone(),
        path: candidate.path.clone(),
        status: "verified_span",
        line_span: Some(LineSpan {
            start: start + 1,
            end,
            line_count: span_lines.len(),
        }),
        matched_terms,
        lines: span_lines,
        note: None,
    }
}

fn unresolved_target(candidate: &CandidateTarget, rank: usize, note: String) -> VerifiedTarget {
    VerifiedTarget {
        rank,
        source: candidate.source.clone(),
        kind: candidate.kind.clone(),
        target: candidate.target.clone(),
        path: candidate.path.clone(),
        status: "unresolved",
        line_span: None,
        matched_terms: Vec::new(),
        lines: Vec::new(),
        note: Some(note),
    }
}
