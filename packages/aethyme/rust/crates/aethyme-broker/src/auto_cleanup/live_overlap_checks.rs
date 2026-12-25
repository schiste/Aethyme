//! Whether a checkout overlaps one a live session uses.

use super::*;

pub(crate) fn live_worktree_overlap(
    candidate: &ResolvedWorktreePath,
    live: &ResolvedWorktreePath,
) -> LiveOverlapEvidence {
    let candidate_paths = [&candidate.raw, &candidate.canonical_or_raw];
    let live_paths = [&live.raw, &live.canonical_or_raw];
    let paths_overlap = candidate_paths.iter().any(|candidate_path| {
        live_paths.iter().any(|live_path| {
            live_path.starts_with(candidate_path) || candidate_path.starts_with(live_path)
        })
    });
    let git_identity_matches = candidate
        .git_dir
        .as_ref()
        .zip(live.git_dir.as_ref())
        .is_some_and(|(candidate_git_dir, live_git_dir)| candidate_git_dir == live_git_dir);
    if paths_overlap || git_identity_matches {
        LiveOverlapEvidence::Overlap
    } else if !candidate.resolution_errors.is_empty() || !live.resolution_errors.is_empty() {
        LiveOverlapEvidence::Unknown
    } else {
        LiveOverlapEvidence::Disjoint
    }
}

pub(super) fn first_live_worktree_overlap(
    candidate: &ResolvedWorktreePath,
    live: &[ResolvedWorktreePath],
) -> Option<(usize, LiveOverlapEvidence)> {
    live.iter().enumerate().find_map(
        |(index, live)| match live_worktree_overlap(candidate, live) {
            LiveOverlapEvidence::Disjoint => None,
            evidence => Some((index, evidence)),
        },
    )
}

pub(crate) fn overlap_resolution_error(
    candidate: &ResolvedWorktreePath,
    live: &ResolvedWorktreePath,
) -> String {
    candidate
        .resolution_errors
        .iter()
        .chain(&live.resolution_errors)
        .cloned()
        .collect::<Vec<_>>()
        .join("; ")
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}
