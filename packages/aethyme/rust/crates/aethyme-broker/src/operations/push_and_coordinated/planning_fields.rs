//! Fields added to a push's details.

use super::*;

pub(super) fn add_operation_liveness(details: &mut serde_json::Value, liveness: serde_json::Value) {
    if let Some(details) = details.as_object_mut() {
        details.insert("operation_liveness".into(), liveness);
    }
}

pub(super) fn add_failure_stderr_if_complete(
    details: &mut serde_json::Value,
    stderr: &[u8],
    stderr_truncated: bool,
) {
    if !stderr_truncated {
        add_failure_stderr(details, stderr);
    }
}

pub(super) fn with_push_planning(
    mut extra: serde_json::Value,
    planning: &PushPlanning,
) -> serde_json::Value {
    if let (Some(extra), Some(push)) = (extra.as_object_mut(), planning.journal_value()) {
        extra.insert("push_reconciliation".into(), push);
    }
    extra
}

/// Push sources that mean something different in each worktree.
///
/// Refs under `refs/` are shared by every worktree of a repository, so
/// `main:refs/heads/x` resolves identically wherever the command runs. `HEAD`
/// does not -- it is per-worktree state. `broker git` executes inside the
/// *session* worktree rather than the caller's, so a `HEAD:` refspec sent from
/// somewhere else silently publishes the session's commit under the caller's
/// chosen branch name, and the push reports success (#269).
pub(crate) fn worktree_relative_push_sources(args: &[String]) -> Vec<String> {
    let Some(args) = git_subcommand_args(args) else {
        return Vec::new();
    };
    if args.first().map(String::as_str) != Some("push") {
        return Vec::new();
    }
    args.iter()
        .skip(1)
        .filter(|argument| !argument.starts_with('-'))
        .filter(|argument| {
            let refspec = argument.strip_prefix('+').unwrap_or(argument);
            let source = refspec.split(':').next().unwrap_or(refspec);
            let base = source.split(['~', '^']).next().unwrap_or(source);
            base == "HEAD" || base == "@" || base.starts_with("@{")
        })
        .cloned()
        .collect()
}
