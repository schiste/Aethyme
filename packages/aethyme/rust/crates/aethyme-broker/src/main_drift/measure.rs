//! Measuring drift and caching it.

use super::*;

/// Compare `head` with the default branch at `commit`. Preserve Git failures
/// so refusing callers can explain why the comparison is unknown.
pub(crate) fn measure(
    repo: &GitRepo,
    reference: &str,
    commit: &str,
    head: &str,
    catch_up: CatchUp,
) -> Result<DefaultBranchDrift, GitError> {
    let (ahead, behind) = repo.symmetric_commit_counts(head, commit)?;
    // Nothing merged since the branch left the default branch: it cannot
    // conflict with it, so skip the simulation.
    let conflicts = if behind == 0 {
        Vec::new()
    } else {
        repo.merge_tree_simulate(commit, head)?.conflicts
    };
    let remote = reference
        .split_once('/')
        .map_or("origin", |(remote, _)| remote);
    Ok(DefaultBranchDrift {
        reference: reference.to_string(),
        commit: commit.to_string(),
        head: head.to_string(),
        behind,
        ahead,
        would_conflict: !conflicts.is_empty(),
        conflicting_paths: conflicts.into_iter().take(CONFLICT_SAMPLE).collect(),
        sync_impact: SyncImpact::Unknown,
        suggested_command: (behind > 0).then(|| catch_up.command(remote, reference)),
    })
}

pub(crate) fn cache_key(session_id: i64) -> String {
    format!("{DRIFT_CACHE_PREFIX}{session_id}")
}

/// A cached measurement, only when it was taken for exactly these refs.
pub(crate) fn cached(raw: Option<&str>, head: &str, commit: &str) -> Option<DefaultBranchDrift> {
    let drift: DefaultBranchDrift = serde_json::from_str(raw?).ok()?;
    (drift.head == head && drift.commit == commit).then_some(drift)
}
