//! Advice on unpushed and uncommitted work.

use super::*;

/// One advice row per session holding unpushed commits, plus one for an
/// integration branch running ahead of upstream.
pub(in super::super) fn unpushed_work_advice(
    report: &crate::UnpushedWorkReport,
    now_ms: i64,
) -> Vec<StatusAdvice> {
    let age = |at: Option<i64>| {
        crate::unpushed::describe_age(now_ms.saturating_sub(at.unwrap_or(now_ms)))
    };
    let mut advice = report
        .sessions
        .iter()
        .map(|work| {
            let mut commands = vec![work.command.clone()];
            if !report.push_session_branches {
                // Without the repository opt-in the push command refuses, so
                // naming only it would be a dead end.
                commands.push(
                    "opt in: commit `push_session_branches = true` under [delivery] in \
                     .aethyme/config.toml on the default branch"
                        .into(),
                );
            }
            StatusAdvice {
                id: "session.unpushed-commits",
                severity: work.severity,
                reason: "committed session work exists only in this worktree",
                summary: format!(
                    "session {} has {} {} on no remote; the oldest is {} old. Push the session \
                     branch so the work survives this worktree and this disk",
                    work.session_id,
                    work.unpushed_commits,
                    plural_word(work.unpushed_commits as usize, "commit", "commits"),
                    age(work.oldest_unpushed_at_ms),
                ),
                session_id: Some(work.session_id),
                queue_entry_id: None,
                evidence: vec![
                    format!("branch {}", work.branch),
                    format!("head {}", short_commit(&work.head)),
                ],
                commands,
            }
        })
        .collect::<Vec<_>>();
    if let Some(integration) = &report.integration {
        // Nothing adds to integration any more, but commits promoted before
        // local promotion was removed are still work at risk, so the row stays.
        let remedy = "This repository is verify-only and no longer uses integration: ship these \
             commits through a pull request, or confirm they landed and drop them";
        advice.push(StatusAdvice {
            id: "integration.unpublished-work",
            severity: integration.severity,
            reason: "integration holds promoted work upstream lacks",
            summary: format!(
                "{} carries {} {} {} lacks ({} on no remote at all); the oldest is {} old. \
                 {remedy}",
                integration.branch,
                integration.unpublished_commits,
                plural_word(
                    integration.unpublished_commits as usize,
                    "commit",
                    "commits"
                ),
                integration.upstream_ref,
                integration.on_no_remote,
                age(integration.oldest_unpublished_at_ms),
            ),
            session_id: None,
            queue_entry_id: None,
            evidence: vec![
                format!("{} {}", integration.branch, short_commit(&integration.head)),
                format!("upstream {}", integration.upstream_ref),
            ],
            commands: vec![format!(
                "git log --oneline --cherry-pick --right-only {}...{}",
                integration.upstream_ref, integration.branch
            )],
        });
    }
    advice
}

pub(in super::super) fn dirty_worktree_advice(agent: &AgentView, dirty: &[String]) -> StatusAdvice {
    let summary = format!(
        "session {} has {} uncommitted change(s); commit through the managed pre-commit lane before submit because only committed work integrates",
        agent.session.id,
        dirty.len()
    );
    let worktree = shell_quote(&agent.session.worktree_path);
    StatusAdvice {
        id: "session.dirty-worktree",
        severity: StatusAdviceSeverity::Warning,
        reason: "dirty_worktree",
        summary,
        session_id: Some(agent.session.id),
        queue_entry_id: None,
        evidence: path_evidence("dirty", dirty),
        commands: vec![
            format!("git -C {worktree} status --short"),
            format!("git -C {worktree} add ..."),
            format!("git -C {worktree} commit"),
        ],
    }
}
