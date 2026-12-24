//! A push that sent no update.

use super::*;

/// Whether a failed push provably sent no ref update: its trace ended inside
/// the ref listing ([`GitTransferTrace::ended_before_remote_refs_listed`])
/// and every push URL uses a built-in transport.
pub(super) fn push_provably_sent_no_update(
    args: &[String],
    trace: Option<&GitTransferTrace>,
    cwd: &Path,
    remote: Option<&str>,
) -> bool {
    is_push(args)
        && trace.is_some_and(GitTransferTrace::ended_before_remote_refs_listed)
        // Read only on this rare path, after the trace already qualified.
        && remote.is_some_and(|remote| push_remote_uses_builtin_transports(cwd, remote))
}

pub(super) fn classify_github_refusal_if_complete(
    args: &[String],
    exit_code: Option<i32>,
    stderr: &[u8],
    stderr_truncated: bool,
) -> Option<serde_json::Value> {
    if stderr_truncated {
        return None;
    }
    classify_github_refusal(args, exit_code, stderr)
}
