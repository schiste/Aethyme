//! The one-line status summary.

use super::*;

pub(in super::super) fn status_summary(
    agents: &[AgentView],
    overlap_count: usize,
    overlap_pairs: OverlapPairCounts,
    promoted_conflict_count: usize,
    dirty_sessions: usize,
    integration: &SummaryIntegration,
) -> StatusSummary {
    let live_sessions = agents.len();
    let active_sessions = agents
        .iter()
        .filter(|agent| agent.derived_status == SessionStatus::Active)
        .count();
    let idle_sessions = agents
        .iter()
        .filter(|agent| agent.derived_status == SessionStatus::Idle)
        .count();
    let stale_sessions = agents
        .iter()
        .filter(|agent| agent.derived_status == SessionStatus::Stale)
        .count();
    // No session moves integration: submit verifies and never promotes.
    let may_move_integration = false;

    let sessions = session_summary_phrase(
        live_sessions,
        active_sessions,
        idle_sessions,
        stale_sessions,
    );
    let overlaps = overlap_summary_phrase(overlap_pairs, promoted_conflict_count);
    let integration_phrase = integration_summary_phrase(integration);
    let mut notes = Vec::new();
    if dirty_sessions > 0 {
        notes.push(format!(
            "{} dirty {} need commit before submit",
            dirty_sessions,
            plural_word(dirty_sessions, "session", "sessions")
        ));
    }
    notes.push("verify-only: submit does not move integration".to_string());

    let commands = Vec::new();

    StatusSummary {
        message: format!(
            "{sessions}; {overlaps}; {integration_phrase}; {}",
            notes.join("; ")
        ),
        live_sessions,
        active_sessions,
        idle_sessions,
        stale_sessions,
        dirty_sessions,
        overlap_count,
        promoted_conflict_count,
        integration_relation: integration.relation,
        integration_ahead_main_commits: integration.ahead_baseline_commits,
        integration_head: integration.head.clone(),
        baseline_ref: integration.baseline_ref.clone(),
        baseline_head: integration.baseline_head.clone(),
        main_head: integration.main_head.clone(),
        integration_ahead_local_main_commits: integration.ahead_main_commits,
        may_move_integration,
        commands,
    }
}

pub(in super::super) fn session_summary_phrase(
    live_sessions: usize,
    active_sessions: usize,
    idle_sessions: usize,
    stale_sessions: usize,
) -> String {
    if live_sessions == 0 {
        return "no live sessions".into();
    }
    if live_sessions == 1 {
        if active_sessions == 1 {
            return "1 active session".into();
        }
        if idle_sessions == 1 {
            return "1 idle session".into();
        }
        if stale_sessions == 1 {
            return "1 stale session".into();
        }
        return "1 live session".into();
    }

    let mut parts = Vec::new();
    if active_sessions > 0 {
        parts.push(format!("{active_sessions} active"));
    }
    if idle_sessions > 0 {
        parts.push(format!("{idle_sessions} idle"));
    }
    if stale_sessions > 0 {
        parts.push(format!("{stale_sessions} stale"));
    }
    if parts.is_empty() {
        format!("{live_sessions} live sessions")
    } else {
        format!("{live_sessions} live sessions ({})", parts.join(", "))
    }
}

/// Overlapping session pairs, and how many of them Git says would conflict.
#[derive(Debug, Clone, Copy, Default)]
pub(in super::super) struct OverlapPairCounts {
    pub(in super::super) pairs: usize,
    pub(in super::super) conflicting: usize,
}

pub(in super::super) fn overlap_summary_phrase(
    overlaps: OverlapPairCounts,
    promoted_conflict_count: usize,
) -> String {
    let live = match overlaps {
        OverlapPairCounts { pairs: 0, .. } => None,
        OverlapPairCounts {
            pairs,
            conflicting: 0,
        } => Some(format!(
            "{pairs} overlapping session {}",
            plural_word(pairs, "pair", "pairs")
        )),
        OverlapPairCounts { pairs, conflicting } => Some(format!(
            "{pairs} overlapping session {} ({conflicting} conflicting)",
            plural_word(pairs, "pair", "pairs")
        )),
    };
    let promoted = (promoted_conflict_count > 0).then(|| {
        format!(
            "{} promoted {}",
            promoted_conflict_count,
            plural_word(promoted_conflict_count, "conflict", "conflicts")
        )
    });
    match (live, promoted) {
        (None, None) => "no overlaps".into(),
        (Some(live), None) => live,
        (None, Some(promoted)) => promoted,
        (Some(live), Some(promoted)) => format!("{live}, {promoted}"),
    }
}

/// Short name for a baseline ref: `origin/main`, `main`, or `checkout` for
/// the HEAD fallback, which is not the default branch by any evidence.
pub(in super::super) fn baseline_label(baseline_ref: &str) -> &str {
    if baseline_ref == "HEAD" {
        return "checkout";
    }
    baseline_ref
        .strip_prefix("refs/remotes/")
        .or_else(|| baseline_ref.strip_prefix("refs/heads/"))
        .unwrap_or(baseline_ref)
}
