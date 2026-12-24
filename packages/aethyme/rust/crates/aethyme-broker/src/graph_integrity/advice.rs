//! Verifying a commit for advice.

use super::*;

/// Check one local commit's tree for the brokered pull-request lane (#292).
///
/// Infallible on purpose: the verdict is advice, so every failure to reach
/// one -- an unreadable policy, a head not fetched locally, a slot or
/// checkout error -- becomes an `Error` outcome, reported as `unknown`, and
/// never an error that could stop the merge. `None` means the repository does
/// not declare committed graph fragments authoritative.
#[cfg(test)]
pub(crate) fn verify_commit_for_advice(
    main_root: &Path,
    checkout: &crate::GitRepo,
    commit: &str,
) -> Option<GraphIntegrityOutcome> {
    let policy = match GraphIntegrityPolicy::load(checkout.root()) {
        Ok(policy) => policy,
        Err(error) => {
            return Some(graph_error(
                String::new(),
                String::new(),
                None,
                format!("cannot read the graph policy: {error}"),
            ));
        }
    };
    if !policy.enforces_committed_fragments() {
        return None;
    }
    if let Some(reason) = crate::git::graph_verification_environment_refusal() {
        return Some(graph_error(
            String::new(),
            policy.digest(),
            None,
            reason.to_owned(),
        ));
    }
    let _git_environment = crate::git::graph_verification_git_guard();
    let root_plan = crate::verification::default_worktree_root_plan(main_root);
    Some(verify_commit_for_advice_with_policy_and_worktree_root_plan(
        main_root, checkout, commit, &root_plan, policy,
    ))
}

pub(crate) fn verify_commit_for_advice_with_worktree_root_plan(
    main_root: &Path,
    checkout: &crate::GitRepo,
    commit: &str,
    root_plan: &crate::WorktreeRootPlan,
) -> Option<GraphIntegrityOutcome> {
    let policy = match GraphIntegrityPolicy::load(checkout.root()) {
        Ok(policy) => policy,
        Err(error) => {
            return Some(graph_error(
                String::new(),
                String::new(),
                None,
                format!("cannot read the graph policy: {error}"),
            ));
        }
    };
    if !policy.enforces_committed_fragments() {
        return None;
    }
    Some(verify_commit_for_advice_with_policy_and_worktree_root_plan(
        main_root, checkout, commit, root_plan, policy,
    ))
}

fn verify_commit_for_advice_with_policy_and_worktree_root_plan(
    main_root: &Path,
    checkout: &crate::GitRepo,
    commit: &str,
    root_plan: &crate::WorktreeRootPlan,
    policy: GraphIntegrityPolicy,
) -> GraphIntegrityOutcome {
    let unknown = |policy_digest: String, reason: String| {
        graph_error(String::new(), policy_digest, None, reason)
    };
    let policy_digest = policy.digest();
    if let Some(reason) = crate::git::graph_verification_environment_refusal() {
        return unknown(policy_digest, reason.to_owned());
    }
    let _git_environment = crate::git::graph_verification_git_guard();
    let Some(commit_oid) = checkout.resolve_ref(commit) else {
        return unknown(
            policy_digest,
            format!("commit {commit} is not available locally; fetch it to verify its graph"),
        );
    };
    let placement = match preflight_graph_snapshot_slot(
        main_root,
        checkout,
        &commit_oid,
        root_plan,
        "graph-integrity",
    ) {
        Ok(placement) => placement,
        Err(error) => {
            return unknown(
                policy_digest,
                format!("cannot preflight graph verification snapshot: {error}"),
            );
        }
    };
    let mut slot =
        match crate::verification::ExactTreeVerificationSlot::acquire_at_planned_placement(
            main_root, placement,
        ) {
            Ok(slot) => slot,
            Err(error) => {
                return unknown(
                    policy_digest,
                    format!("cannot acquire a verification slot: {error}"),
                );
            }
        };
    let outcome = match slot.materialize(checkout, &commit_oid) {
        Ok(disposable) => verify_disposable_checkout(&disposable, &policy),
        Err(error) => graph_error(
            String::new(),
            policy_digest,
            None,
            format!("cannot materialize commit {commit_oid}: {error}"),
        ),
    };
    slot.cleanup();
    outcome
}
