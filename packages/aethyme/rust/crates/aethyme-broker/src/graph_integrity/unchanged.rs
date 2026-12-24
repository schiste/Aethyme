//! Verifying a checkout without changing it.

use super::*;

/// Verify the caller's exact working state without mutating its worktree or
/// index. A synthetic commit materializes staged, unstaged, and untracked
/// content captured by [`crate::GitRepo::working_tree_hash`].
pub(crate) fn verify_checkout_without_mutation(
    main_root: &Path,
    checkout: &crate::GitRepo,
    policy: &GraphIntegrityPolicy,
) -> Result<GraphIntegrityOutcome, crate::BrokerOpError> {
    if let Some(reason) = crate::git::graph_verification_environment_refusal() {
        return Ok(graph_error(
            String::new(),
            policy.digest(),
            None,
            reason.to_owned(),
        ));
    }
    let _git_environment = crate::git::graph_verification_git_guard();
    if !policy.enforces_committed_fragments() {
        return Ok(verify_disposable_checkout(checkout, policy));
    }
    let root_plan = crate::verification::default_worktree_root_plan(main_root);
    verify_checkout_without_mutation_with_worktree_root_plan(
        main_root, checkout, policy, &root_plan,
    )
}

pub(crate) fn verify_checkout_without_mutation_with_worktree_root_plan(
    main_root: &Path,
    checkout: &crate::GitRepo,
    policy: &GraphIntegrityPolicy,
    root_plan: &crate::WorktreeRootPlan,
) -> Result<GraphIntegrityOutcome, crate::BrokerOpError> {
    if let Some(reason) = crate::git::graph_verification_environment_refusal() {
        return Ok(graph_error(
            String::new(),
            policy.digest(),
            None,
            reason.to_owned(),
        ));
    }
    let _git_environment = crate::git::graph_verification_git_guard();
    if !policy.enforces_committed_fragments() {
        return Ok(verify_disposable_checkout(checkout, policy));
    }
    let tree = checkout.working_tree_hash_at("graph_integrity_tree_hash")?;
    if let Some(outcome) =
        absent_graph_outcome(checkout, policy, "HEAD", &tree, GraphSubject::WorkingState)
    {
        return Ok(outcome);
    }
    let head = checkout.head_commit()?;
    let commit = checkout.commit_tree(
        &tree,
        &[&head],
        "chore(broker): materialize exact graph-integrity verification tree",
        &crate::attribution::Attribution::broker_only(),
    )?;
    let placement =
        preflight_graph_snapshot_slot(main_root, checkout, &commit, root_plan, "graph-integrity")?;
    let mut slot = crate::verification::ExactTreeVerificationSlot::acquire_at_planned_placement(
        main_root, placement,
    )?;
    let disposable = slot.materialize(checkout, &commit)?;
    let outcome = verify_disposable_checkout(&disposable, policy);
    slot.cleanup();
    Ok(outcome)
}
