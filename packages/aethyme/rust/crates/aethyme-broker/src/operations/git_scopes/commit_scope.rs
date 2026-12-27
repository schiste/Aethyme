//! Scopes of session commits.

use super::*;

/// Whether `args` is a plain `git commit` with no leading global options.
/// Global options (`-C`, `--git-dir`, `-c`) could move the commit elsewhere.
pub(in super::super) fn is_plain_commit(args: &[String]) -> bool {
    args.first().is_some_and(|command| command == "commit")
}

/// The audit scope recorded for a session-branch commit.
pub(in super::super) fn session_commit_record_scope(branch_ref: &str) -> String {
    format!("{SESSION_COMMIT_SCOPE_PREFIX}{branch_ref}")
}

/// The lane a journaled session-branch commit holds, recomputed from its
/// record. `None` keeps any other record repository-wide.
pub(in super::super) fn recorded_session_commit_scope(
    args: &[String],
    scope: &str,
) -> Option<String> {
    if !is_plain_commit(args) {
        return None;
    }
    let branch_ref = scope.strip_prefix(SESSION_COMMIT_SCOPE_PREFIX)?;
    let branch = branch_ref.strip_prefix("refs/heads/")?;
    ref_component(branch).then(|| format!("git-ref/{branch_ref}"))
}

pub(in super::super) fn scopes_conflict(
    _provider: OperationProvider,
    left: Option<&str>,
    right: Option<&str>,
) -> bool {
    if left.is_some_and(|scope| scope.starts_with("git-ref/"))
        || right.is_some_and(|scope| scope.starts_with("git-ref/"))
    {
        // A legacy/wide unknown operation may have touched any Git resource.
        // Narrowing a new command cannot evade that existing uncertainty.
        left.is_none() || right.is_none() || left == right
    } else {
        left == right
    }
}
