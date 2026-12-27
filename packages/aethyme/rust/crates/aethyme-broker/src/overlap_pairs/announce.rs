//! Advice and the cached conflicting paths.

use super::*;

/// One `session.mid-merge` advice row per live session whose worktree is
/// part-way through a merge, rebase, cherry-pick or revert. Read from each
/// worktree's Git directory without running Git: `status` must not fork per
/// session. An agent stuck mid-merge is often why its work has stopped.
pub(crate) fn mid_operation_advice(agents: &[crate::AgentView]) -> Vec<crate::StatusAdvice> {
    agents
        .iter()
        .filter(|agent| !agent.derived_status.is_closed())
        .filter_map(|agent| {
            let worktree = Path::new(&agent.session.worktree_path);
            let operation = crate::git::worktree_operation_in_progress(worktree)?;
            let quoted = format!("'{}'", agent.session.worktree_path.replace('\'', "'\\''"));
            Some(crate::StatusAdvice {
                id: "session.mid-merge",
                severity: crate::StatusAdviceSeverity::Warning,
                reason: "the session's worktree is part-way through a Git operation",
                summary: format!(
                    "session {} is mid-{operation}; its overlaps cannot be classified and its \
                     work cannot be submitted until the {operation} is finished or aborted",
                    agent.session.id
                ),
                session_id: Some(agent.session.id),
                queue_entry_id: None,
                evidence: vec![agent.session.worktree_path.clone()],
                commands: vec![
                    format!("git -C {quoted} status"),
                    format!("git -C {quoted} {operation} --continue"),
                    format!("git -C {quoted} {operation} --abort"),
                ],
            })
        })
        .collect()
}

pub(super) fn announcement_signature(pair: &OverlapPair) -> String {
    format!(
        "{}|{}|{}",
        pair.severity.as_str(),
        pair.classified,
        pair.conflicting_paths.join("\n")
    )
}

pub(super) fn read_cache(store: &crate::store::BrokerStore) -> BTreeMap<String, CachedPair> {
    store
        .meta_get(PAIR_CACHE_META_KEY)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Paths Git reported as conflicting between two sessions at the last
/// classification, or `None` when the pair was never classified. For
/// surfaces that hold a store but no broker, such as the post-commit radar.
pub(crate) fn cached_conflicting_paths(
    store: &crate::store::BrokerStore,
    first: i64,
    second: i64,
) -> Option<Vec<String>> {
    read_cache(store)
        .remove(&pair_key_string((first.min(second), first.max(second))))
        .filter(|entry| entry.classified)
        .map(|entry| entry.conflicting_paths)
}
