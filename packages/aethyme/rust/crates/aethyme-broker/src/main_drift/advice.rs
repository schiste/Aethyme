//! Advice about a branch behind main.

use super::*;

impl crate::Broker {
    /// One `session.behind-main` row per live session whose branch the
    /// default branch has moved past: info while it still merges cleanly, a
    /// warning when merging would conflict.
    ///
    /// No network: it compares with the last fetched default branch. A cached
    /// verdict is reused while both refs are unchanged; otherwise at most
    /// [`STATUS_REMEASURE_BUDGET`] sessions are re-measured per call.
    pub(crate) fn behind_main_advice(&self) -> Vec<crate::StatusAdvice> {
        let repo = self.repo_handle();
        let Some(default) = crate::session_push::tracked_default(repo) else {
            return Vec::new();
        };
        let Ok(sessions) = self.store_ref().live_sessions() else {
            return Vec::new();
        };
        let reference = format!("{}/{}", default.remote, default.branch);
        let mut budget = STATUS_REMEASURE_BUDGET;
        let mut graph_budget = STATUS_REMEASURE_BUDGET;
        let mut advice = Vec::new();
        for session in sessions {
            // A session working on the default branch itself is the default
            // branch's local copy, not a branch that can fall behind it.
            if session.branch == default.branch {
                continue;
            }
            let Some(head) = repo.resolve_ref(&format!("refs/heads/{}", session.branch)) else {
                continue;
            };
            let key = cache_key(session.id);
            let raw = self.store_ref().meta_get(&key).ok().flatten();
            let mut drift = match cached(raw.as_deref(), &head, &default.commit) {
                Some(drift) => drift,
                None if budget > 0 => {
                    budget -= 1;
                    let catch_up =
                        self.session_catch_up(session.id, &default.remote, &session.branch);
                    let Ok(drift) = measure(repo, &reference, &default.commit, &head, catch_up)
                    else {
                        continue;
                    };
                    if let Ok(raw) = serde_json::to_string(&drift) {
                        crate::warn_unrecorded(
                            "cache the default-branch comparison",
                            self.store_ref().meta_set(&key, &raw),
                        );
                    }
                    drift
                }
                None => continue,
            };
            drift.sync_impact = SyncImpact::Unknown;
            if drift.behind > 0 {
                let catch_up = self.session_catch_up(session.id, &default.remote, &session.branch);
                drift.suggested_command = Some(catch_up.command(&default.remote, &reference));
                if graph_budget > 0 {
                    graph_budget -= 1;
                    assess_sync_impact(
                        repo,
                        std::path::Path::new(&session.worktree_path),
                        &mut drift,
                    );
                }
            }
            if let Some(row) = behind_main_row(session.id, &drift) {
                advice.push(row);
            }
        }
        advice
    }
}

pub(super) fn behind_main_row(
    session_id: i64,
    drift: &DefaultBranchDrift,
) -> Option<crate::StatusAdvice> {
    if drift.behind == 0 {
        return None;
    }
    let (severity, reason, summary) = if drift.would_conflict {
        (
            crate::StatusAdviceSeverity::Warning,
            "the default branch moved and now conflicts with the session",
            format!(
                "session {session_id} is {} commit(s) behind {}, and merging it would conflict \
                 in {}; catch up before the pull request does",
                drift.behind,
                drift.reference,
                drift.conflicting_paths.join(", ")
            ),
        )
    } else if drift.sync_impact == SyncImpact::Disjoint {
        (
            crate::StatusAdviceSeverity::Info,
            "the changed surfaces are graph-disjoint",
            format!(
                "session {session_id} is {} commit(s) behind {}; graph impact is disjoint, so intermediate sync may be deferred; validate the current merge candidate before merging",
                drift.behind, drift.reference
            ),
        )
    } else {
        (
            crate::StatusAdviceSeverity::Info,
            "the default branch moved under the session",
            format!(
                "session {session_id} is {} commit(s) behind {}; it still merges cleanly",
                drift.behind, drift.reference
            ),
        )
    };
    Some(crate::StatusAdvice {
        id: "session.behind-main",
        severity,
        reason,
        summary,
        session_id: Some(session_id),
        queue_entry_id: None,
        evidence: vec![
            format!("head {}", &drift.head[..drift.head.len().min(12)]),
            format!(
                "{} {}",
                drift.reference,
                &drift.commit[..drift.commit.len().min(12)]
            ),
        ],
        commands: drift.suggested_command.iter().cloned().collect(),
    })
}
