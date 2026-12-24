//! Wording the advice.

use super::*;

pub(super) fn render(
    session_a: i64,
    session_b: i64,
    pair: &PairEvidence,
    agents: &BTreeMap<i64, &AgentView>,
    (remote, branch): (&str, &str),
) -> Option<StatusAdvice> {
    let default = SideEvidence::default();
    let side = |id| pair.sides.get(&id).unwrap_or(&default);
    let (lander, why) = choose_lander((session_a, side(session_a)), (session_b, side(session_b)));
    let other = if lander == session_a {
        session_b
    } else {
        session_a
    };
    let lander_view = agents.get(&lander)?;
    let other_view = agents.get(&other)?;

    let mut targets = pair.paths.clone();
    targets.extend(pair.symbols.iter().map(|symbol| format!("symbol {symbol}")));
    let targets = targets.join(", ");
    let mut evidence = Vec::new();
    for path in &pair.paths {
        evidence.push(format!(
            "{path}: sessions {session_a} and {session_b} committed changes to the same or adjacent lines"
        ));
    }
    for symbol in &pair.symbols {
        evidence.push(format!(
            "symbol {symbol}: declared intents conflict (one side rewrites or removes it)"
        ));
    }
    evidence.push(format!("why session {lander}: {why}"));
    evidence.push(format!(
        "session {lander} lands only the shared change to {targets} as its own small pull \
         request; unrelated work stays for a follow-up, so the shared change is not held up by it"
    ));
    Some(StatusAdvice {
        id: ADVICE_ID,
        severity: StatusAdviceSeverity::Warning,
        reason: "two live sessions change the same target",
        summary: format!(
            "Land the shared change first: session {lander} commits only the shared edit to \
             {targets}, pushes it and it merges; then sessions {session_a} and {session_b} both \
             rebase on {remote}/{branch} instead of stacking on each other"
        ),
        session_id: Some(lander),
        queue_entry_id: None,
        evidence,
        commands: vec![
            format!("aethyme broker push --session {lander} --pr"),
            rebase_command(&lander_view.session.worktree_path, remote, branch),
            rebase_command(&other_view.session.worktree_path, remote, branch),
        ],
    })
}

/// Collect the committed-hunk evidence for one path shared by two branches.
pub(super) fn path_evidence(
    repo: &GitRepo,
    heads: (&str, &str),
    path: &str,
) -> Option<(Option<i64>, Option<i64>)> {
    let base = repo.merge_base(heads.0, heads.1).ok()?;
    let a = parse_regions(&repo.zero_context_diff(&base, heads.0, path).ok()?);
    let b = parse_regions(&repo.zero_context_diff(&base, heads.1, path).ok()?);
    if a.is_empty() || b.is_empty() || !hunks_collide(&a, &b) {
        return None;
    }
    Some((
        repo.first_commit_time_touching(&base, heads.0, path)
            .ok()
            .flatten(),
        repo.first_commit_time_touching(&base, heads.1, path)
            .ok()
            .flatten(),
    ))
}

pub(super) fn rewrites(operation: ScopeOperation) -> bool {
    matches!(operation, ScopeOperation::Replace | ScopeOperation::Remove)
}
