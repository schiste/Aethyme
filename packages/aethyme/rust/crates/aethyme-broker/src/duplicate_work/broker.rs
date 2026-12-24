//! Duplicate work of one session.

use super::*;

pub(super) fn duplicate_target(session: &Session, prs_by_head: &BTreeMap<String, i64>) -> Target {
    let (task_paths, task_words) = task_evidence(session.task.as_deref().unwrap_or_default());
    Target {
        branch: session.branch.clone(),
        own_pr: prs_by_head.get(&session.branch).copied(),
        task_paths,
        task_words,
        task_prs: session
            .task
            .as_deref()
            .map(pr_numbers_in_task)
            .unwrap_or_default(),
    }
}

impl Broker {
    /// Other sessions that look like the same work as `session`, strongest
    /// reason first. Closed sessions never count.
    ///
    /// Whether two sessions look like the same work depends only on their
    /// branches, tasks and the cached PR listing, never on liveness. So
    /// liveness is derived only for the sessions that match, usually none:
    /// building the whole agents view here was all of `push`'s finalization
    /// (785 ms on average, 15 pushes, 2026-11-12) to report nothing.
    pub fn duplicate_work_for(&mut self, session: &Session) -> Vec<DuplicateWork> {
        let prs_by_head = self.cached_open_prs_by_head();
        let mine = duplicate_target(session, &prs_by_head);
        let agents = self
            .agents_where(crate::clock::epoch_ms(), |other| {
                other.id != session.id
                    && compare(&mine, &duplicate_target(other, &prs_by_head)).is_some()
            })
            .unwrap_or_default();
        duplicates_among(session, &agents, &prs_by_head)
    }

    /// One `session.duplicate-work` advice row per pair of sessions that look
    /// like the same work. A warning when both are live, info when one of
    /// them has gone quiet.
    pub(crate) fn duplicate_work_advice(&self, agents: &[AgentView]) -> Vec<StatusAdvice> {
        let prs_by_head = self.cached_open_prs_by_head();
        // Parse each nonclosed task once, not once per compared pair.
        let targets = observed_targets(agents, &prs_by_head);
        let mut advice = Vec::new();
        for (agent, mine) in &targets {
            for duplicate in duplicates_with_targets(
                &agent.session,
                mine,
                targets
                    .iter()
                    .filter(|(other, _)| other.session.id > agent.session.id)
                    .map(|(other, target)| (*other, target)),
            ) {
                let both_live = is_live(agent.derived_status) && is_live(duplicate.status);
                advice.push(StatusAdvice {
                    id: "session.duplicate-work",
                    severity: if both_live {
                        StatusAdviceSeverity::Warning
                    } else {
                        StatusAdviceSeverity::Info
                    },
                    reason: "sessions share a branch, PR, explicit task path or normalized task",
                    summary: format!(
                        "session {} ({}) and session {} ({}): session {} {}; their changes will \
                         keep conflicting until one of them stops or they divide the work",
                        agent.session.id,
                        agent.derived_status.as_str(),
                        duplicate.session_id,
                        duplicate.status.as_str(),
                        duplicate.session_id,
                        duplicate.reason.describe(duplicate.pull_request),
                    ),
                    session_id: Some(agent.session.id),
                    queue_entry_id: None,
                    evidence: [
                        (agent.session.id, agent.session.task.as_deref()),
                        (duplicate.session_id, duplicate.task.as_deref()),
                    ]
                    .into_iter()
                    .map(|(id, task)| format!("session {id}: {}", task.unwrap_or("(no task)")))
                    .collect(),
                    commands: vec![
                        format!(
                            "aethyme broker advanced note send --session {} --to-session {} \
                             --message \"<who continues, who stops>\"",
                            agent.session.id, duplicate.session_id
                        ),
                        "aethyme broker finish --session <the session that should stop>"
                            .to_string(),
                    ],
                });
            }
        }
        advice
    }
}
