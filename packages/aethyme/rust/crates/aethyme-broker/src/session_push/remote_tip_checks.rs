//! What the broker believes the remote session branch holds.

use super::*;

/// Where the remote branch is believed to be before the push reads it: the
/// newer of the oid the last `broker push` recorded and the remote-tracking
/// ref (which Git moves on every fetch and push of the branch, including
/// `broker advanced git` pushes). When they diverge the tracking ref wins;
/// the push lock's read corrects any wrong belief before Git runs.
pub(super) fn believed_remote_tip(
    repo: &GitRepo,
    recorded: Option<&str>,
    tracking: Option<&str>,
) -> Option<String> {
    match (recorded, tracking) {
        (Some(recorded), Some(tracking))
            if recorded != tracking && repo.is_ancestor(tracking, recorded) =>
        {
            Some(recorded.to_string())
        }
        (_, Some(tracking)) => Some(tracking.to_string()),
        (recorded, None) => recorded.map(str::to_string),
    }
}

/// Whether a journaled operation's exact push plan sent `oid` to
/// `branch_ref`. Only the plan the broker resolved before the push counts,
/// never the command line, which may name a symbolic source.
pub(super) fn journal_records_push(details: &str, branch_ref: &str, oid: &str) -> bool {
    let Ok(details) = serde_json::from_str::<serde_json::Value>(details) else {
        return false;
    };
    let push = &details["push_reconciliation"];
    push["planning"].as_str() == Some("planned")
        && push["plan"]["destinations"]
            .as_array()
            .is_some_and(|destinations| {
                destinations.iter().any(|destination| {
                    destination["destination_ref"].as_str() == Some(branch_ref)
                        && destination["proposed_sha"].as_str() == Some(oid)
                })
            })
}

/// Why a push does not freshen: a read-only snapshot never rewrites a branch,
/// and a push its own checks would refuse leaves the branch untouched.
pub(super) fn freshen_not_run_reason(
    freshen: bool,
    admitted: bool,
    locked: bool,
) -> Option<&'static str> {
    match (freshen, admitted, locked) {
        (true, true, true) => None,
        (true, false, _) => Some("push_not_admitted"),
        (true, true, false) => Some("locked"),
        (false, ..) => Some("read_only"),
    }
}
