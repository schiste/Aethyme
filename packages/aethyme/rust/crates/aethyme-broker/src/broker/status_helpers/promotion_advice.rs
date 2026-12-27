//! Advice on graph integrity and promoted work.

use super::*;

pub(in super::super) fn graph_integrity_advice(
    agent: &AgentView,
    graph: &FinishGraphIntegrity,
) -> Option<StatusAdvice> {
    let (id, severity, reason, summary) = match graph.status.verdict() {
        crate::GraphIntegrityVerdict::Disabled | crate::GraphIntegrityVerdict::Fresh => {
            return None;
        }
        crate::GraphIntegrityVerdict::Stale => (
            "graph.stale",
            StatusAdviceSeverity::Warning,
            "graph_stale",
            format!(
                "session {} last checked tree {} with stale committed graph fragments; this is \
                 advice and blocks nothing. Refresh and commit the graph before relying on it",
                agent.session.id,
                short_commit(&graph.tree_hash)
            ),
        ),
        crate::GraphIntegrityVerdict::Unknown => (
            "graph.unknown",
            StatusAdviceSeverity::Notice,
            "graph_unverified",
            format!(
                "session {} last graph-integrity check on tree {} could not reach a verdict \
                 ({}); treat the committed graph as unverified",
                agent.session.id,
                short_commit(&graph.tree_hash),
                graph.status.as_str()
            ),
        ),
    };
    let mut evidence = vec![format!("tree {}", graph.tree_hash)];
    evidence.extend(
        graph
            .changed_paths
            .iter()
            .take(5)
            .map(|path| format!("stale path {path}")),
    );
    Some(StatusAdvice {
        id,
        severity,
        reason,
        summary,
        session_id: Some(agent.session.id),
        queue_entry_id: None,
        evidence,
        commands: vec!["aethyme graph refresh plan --repo .".into()],
    })
}

pub(in super::super) fn promoted_conflict_advice(
    session_id: i64,
    _worktree_path: &str,
    integration_branch: &str,
    conflicts: &[&PromotedConflict],
) -> StatusAdvice {
    let count = conflicts.len();
    let summary = format!(
        "session {session_id} overlaps promoted integration work on {count} path(s); rebase onto {integration_branch} before submit"
    );
    let mut evidence: Vec<String> = conflicts
        .iter()
        .take(5)
        .map(|conflict| {
            format!(
                "path {} (session {}, integration {})",
                conflict.path, conflict.session_path, conflict.promoted_path
            )
        })
        .collect();
    if count > evidence.len() {
        evidence.push(format!("and {} more path(s)", count - evidence.len()));
    }

    let mut commands = Vec::new();
    commands.push(format!(
        "aethyme broker advanced repair --session {session_id}"
    ));
    commands.push(format!("aethyme broker submit --session {session_id}"));

    StatusAdvice {
        id: "session.promoted-conflict",
        severity: StatusAdviceSeverity::Blocked,
        reason: "promoted_conflict",
        summary,
        session_id: Some(session_id),
        queue_entry_id: None,
        evidence,
        commands,
    }
}

pub(in super::super) fn promoted_clean_finish_advice(
    agent: &AgentView,
    entry: &MergeQueueEntry,
) -> StatusAdvice {
    StatusAdvice {
        id: "session.promoted-clean-finish",
        severity: StatusAdviceSeverity::Notice,
        reason: "promoted_clean_finish",
        summary: format!(
            "session {} is promoted and clean; run aethyme broker finish --session {}",
            agent.session.id, agent.session.id
        ),
        session_id: Some(agent.session.id),
        queue_entry_id: Some(entry.id),
        evidence: vec![
            format!("qid {} promoted", entry.id),
            format!("head {}", short_commit(&entry.head_commit)),
        ],
        commands: vec![format!(
            "aethyme broker finish --session {}",
            agent.session.id
        )],
    }
}

/// The session's head and the commits it made that no remote holds.
///
/// "Made" is measured from the session's own bases, not from integration.
/// A session inherits whatever its base carried, and counting another
/// session's unpublished promotions against every session built on top
/// of them is how one five-week backlog read as dozens of stranded
/// worktrees; integration reports that backlog itself. Excluding
/// integration's tip would do the same today, because promotion replays
/// a session's commits under new SHAs -- but only for as long as it
/// does: once integration reaches the session's head any other way (a
/// fast-forward, a hand merge), the session's own unpushed commits would
/// vanish from the count. The session's bases do not depend on how
/// integration moves: the immutable start base and, after a
/// `start --reuse`, the reuse base -- `diff_base`, unless acceptance has
/// since overwritten it with this session's own head. `integration_head`
/// is the fallback base for a session that recorded neither.
///
/// A free function rather than a method so `unpushed_work_within` can run it
/// on worker threads: it reads only the session's own checkout.
pub(in super::super) fn session_off_remote_work(
    session: &Session,
    upstream: Option<&str>,
    integration_head: Option<&str>,
) -> Result<Option<(String, crate::unpushed::OffRemoteWork)>, crate::GitError> {
    let worktree = Path::new(&session.worktree_path);
    if !worktree.exists() {
        return Ok(None);
    }
    let checkout = GitRepo::discover(worktree)?;
    let head = checkout.head_commit()?;
    let mut excluded = Vec::new();
    if let Some(base) = session.adoption_base.as_deref() {
        excluded.push(base.to_string());
    }
    if let Some(base) = session.diff_base.as_deref()
        && session.accepted_session_head.as_deref() != Some(base)
    {
        excluded.push(base.to_string());
    }
    if excluded.is_empty()
        && let Some(integration) = integration_head
    {
        excluded.push(integration.to_string());
    }
    let excluded = excluded
        .iter()
        .map(String::as_str)
        .filter(|base| *base != "HEAD" && checkout.resolve_ref(base).is_some())
        .collect::<Vec<_>>();
    let work = crate::unpushed::off_remote_work(&checkout, &head, &excluded, upstream)?;
    Ok(Some((head, work)))
}
