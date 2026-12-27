//! Comparing what sessions target.

use super::*;

/// Sessions in `agents` that look like the same work as `session`.
pub(super) fn duplicates_among(
    session: &Session,
    agents: &[AgentView],
    prs_by_head: &BTreeMap<String, i64>,
) -> Vec<DuplicateWork> {
    let mine = duplicate_target(session, prs_by_head);
    let targets = observed_targets(agents, prs_by_head);
    duplicates_with_targets(
        session,
        &mine,
        targets.iter().map(|(other, target)| (*other, target)),
    )
}

pub(super) fn observed_targets<'a>(
    agents: &'a [AgentView],
    prs_by_head: &BTreeMap<String, i64>,
) -> Vec<(&'a AgentView, Target)> {
    agents
        .iter()
        .filter(|agent| !agent.derived_status.is_closed())
        .map(|agent| (agent, duplicate_target(&agent.session, prs_by_head)))
        .collect()
}

pub(super) fn duplicates_with_targets<'a>(
    session: &Session,
    mine: &Target,
    targets: impl Iterator<Item = (&'a AgentView, &'a Target)>,
) -> Vec<DuplicateWork> {
    let mut found = targets
        .filter(|(other, _)| other.session.id != session.id)
        .filter_map(|(other, theirs)| {
            let (reason, pull_request) = compare(mine, theirs)?;
            Some(DuplicateWork {
                session_id: other.session.id,
                status: other.derived_status,
                task: other.session.task.clone(),
                reason,
                pull_request,
            })
        })
        .collect::<Vec<_>>();
    found.sort_by_key(|duplicate| {
        (
            duplicate.reason,
            !is_live(duplicate.status),
            duplicate.session_id,
        )
    });
    found
}

/// Why `theirs` looks like the same work as `mine`, if it does.
pub(super) fn compare(
    mine: &Target,
    theirs: &Target,
) -> Option<(DuplicateWorkReason, Option<i64>)> {
    if mine.branch == theirs.branch {
        return Some((
            DuplicateWorkReason::SameBranch,
            mine.own_pr.or(theirs.own_pr),
        ));
    }
    let shared_pr = |own: Option<i64>, other_own: Option<i64>, other_task: &BTreeSet<i64>| {
        own.filter(|pr| other_own == Some(*pr) || other_task.contains(pr))
    };
    if let Some(pr) = shared_pr(mine.own_pr, theirs.own_pr, &theirs.task_prs)
        .or_else(|| shared_pr(theirs.own_pr, mine.own_pr, &mine.task_prs))
    {
        return Some((DuplicateWorkReason::SamePr, Some(pr)));
    }
    if let Some(pr) = mine.task_prs.intersection(&theirs.task_prs).next() {
        return Some((DuplicateWorkReason::TaskMentionsPr, Some(*pr)));
    }
    if !mine.task_paths.is_disjoint(&theirs.task_paths) {
        return Some((DuplicateWorkReason::TaskMentionsPath, None));
    }
    if matching_task_words(&mine.task_words, &theirs.task_words) {
        return Some((DuplicateWorkReason::SameTask, None));
    }
    None
}
