//! Whether a request touches the session's refs.

use super::*;

/// The rescue ref an operation wrote when it is a session rescue push: a
/// push the broker proved confined to `refs/aethyme/rescue/<its session id>`
/// (recomputed from the record, never trusted from a declared scope). Only
/// that session's rescue writes the ref, so an ambiguous rescue leaves only
/// that ref in doubt.
pub(super) fn own_rescue_ref(operation: &CoordinatedOperation) -> Option<String> {
    if operation.provider != OperationProvider::Git {
        return None;
    }
    let command: Vec<String> = serde_json::from_str(&operation.command_json).ok()?;
    git_scopes::recorded_rescue_ref(command.get(1..)?, &operation.scope, operation.session_id)
}

/// The branch an unknown-outcome operation wrote when that branch is its own
/// session's branch: the lane a session push or session commit holds.
/// `None` for every other scope, which keeps blocking as before.
pub(super) fn own_session_branch_scope(
    broker: &mut Broker,
    operation: &CoordinatedOperation,
) -> Option<String> {
    let scope = stored_resource_scope(operation)?;
    let branch = scope.strip_prefix("git-ref/refs/heads/")?;
    // A shared branch (the default branch, the integration branch) is never
    // a session's own, whatever a session record says: its ambiguity always
    // blocks everything.
    if broker
        .shared_branches()
        .iter()
        .any(|shared| shared == branch)
    {
        return None;
    }
    let session = broker.store().session(operation.session_id).ok()?;
    (session.branch == branch).then_some(scope)
}

/// Whether `request` names `branch`: a GitHub command whose ref targets
/// include it (a merge of its pull request, a branch delete,
/// `update-branch`), or a Git command any of whose arguments mentions it or
/// that addresses refs wholesale (`--all`, `--mirror`, `--prune`, `--tags`
/// widen to every branch). Conservative: naming it keeps the block.
pub(super) fn request_names_branch(
    provider: OperationProvider,
    args: &[String],
    gh_named: &[String],
    branch: &str,
) -> bool {
    match provider {
        OperationProvider::Github => gh_named.iter().any(|named| named == branch),
        OperationProvider::Git => args.iter().any(|arg| {
            arg.contains(branch)
                || matches!(arg.as_str(), "--all" | "--mirror" | "--prune" | "--tags")
        }),
    }
}

/// Whether `request` may write `rescue_ref`: it names it, or addresses refs
/// wholesale, which also covers a glob refspec (`refs/*`,
/// `refs/aethyme/*:refs/aethyme/*`) and the matching refspec `:`.
pub(super) fn request_may_touch_rescue_ref(
    provider: OperationProvider,
    args: &[String],
    gh_named: &[String],
    rescue_ref: &str,
) -> bool {
    request_names_branch(provider, args, gh_named, rescue_ref)
        || (provider == OperationProvider::Git
            && args
                .iter()
                .any(|arg| arg.contains('*') || arg.trim_start_matches('+') == ":"))
}
