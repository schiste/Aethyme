//! Planning a reusing start.

use super::*;

impl Broker {
    /// Decide whether a `start` without `--new` continues an existing
    /// session. Reuse needs exactly one idle or parked session of this
    /// session of this caller's tab that is stale or parked, whose recorded
    /// holder is proven gone, with the same task (or an explicitly named
    /// PR). Idle sessions, ones the caller itself holds (a subagent or fork
    /// of the same agent shares its holder), unbound ones and anything held
    /// by a live agent are suggestions at most.
    pub fn plan_start_reuse(&mut self, request: &StartReuseRequest<'_>) -> StartReusePlan {
        let _span = crate::phase_telemetry::span("start_reuse_plan");
        let prs_by_head = self.cached_open_prs_by_head();
        let (task_paths, task_words) = task_evidence(request.task);
        let mut task_prs = pr_numbers_in_task(request.task);
        task_prs.extend(request.pull_request);
        let mine = Target {
            branch: String::new(),
            own_pr: None,
            task_prs,
            task_paths,
            task_words,
        };
        let main_root = self.main_root().to_string_lossy().into_owned();
        let agents = self
            .agents_where(crate::clock::epoch_ms(), |other| {
                other.worktree_path != main_root
                    && compare(&mine, &duplicate_target(other, &prs_by_head)).is_some()
            })
            .unwrap_or_default();
        let mut plan = StartReusePlan::default();
        let mut owned = Vec::new();
        for agent in &agents {
            let session = &agent.session;
            let parked = self.parked_checkout(session.id).is_some();
            let waiting = parked
                || matches!(
                    agent.derived_status,
                    SessionStatus::Idle | SessionStatus::Stale
                );
            if agent.derived_status.is_closed() || !waiting {
                continue;
            }
            let Some((reason, pull_request)) =
                compare(&mine, &duplicate_target(session, &prs_by_head))
            else {
                continue;
            };
            plan.duplicate_candidates += 1;
            let relation = holder_relation(self.store_ref(), session.id, request);
            let tab_match = request
                .tab_name
                .is_some_and(|tab| session.tab_name.as_deref() == Some(tab));
            let owner = if matches!(relation, HolderRelation::Caller) {
                Some("holder")
            } else if tab_match {
                Some("tab")
            } else if request
                .agent_identity
                .is_some_and(|identity| session.agent_identity.as_deref() == Some(identity))
            {
                Some("agent_identity")
            } else {
                None
            };
            // A session another live agent runs, or whose holder cannot be
            // judged, is never touched by a plain start, not even to suggest.
            let free = matches!(
                relation,
                HolderRelation::Caller | HolderRelation::Unbound | HolderRelation::Gone
            );
            if owner.is_none() || !free {
                continue;
            }
            let theirs = duplicate_target(session, &prs_by_head);
            let explicit_pr = request
                .pull_request
                .is_some_and(|pr| theirs.own_pr == Some(pr) || theirs.task_prs.contains(&pr));
            owned.push(StartReuseCandidate {
                session_id: session.id,
                worktree_path: session.worktree_path.clone(),
                status: agent.derived_status,
                parked,
                reason,
                pull_request,
                owner,
                strong: reason == DuplicateWorkReason::SameTask || explicit_pr,
                holder_gone: matches!(relation, HolderRelation::Gone),
            });
        }
        if owned.len() == 1 && owned[0].reusable() {
            plan.reuse = owned.pop();
        } else if !owned.is_empty() {
            plan.suggestion_reason = Some(if owned.len() > 1 {
                "more than one of your sessions matches"
            } else {
                "it cannot be continued automatically: only a stale or parked session \
                 whose holder is gone, from this tab, with the same task or an explicit \
                 PR, is"
            });
            plan.suggestions = owned;
        }
        plan
    }
}
