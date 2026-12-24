//! Payloads for finishing and checkpoint re-anchoring.

use super::*;

/// Build the stable v1 payload for the start of finish cleanup.
///
/// The recovery proof is an additive field produced only by the broker's
/// internal cleanup path; this public constructor keeps its original
/// signature for downstream callers.
pub fn session_finish_cleanup_started_payload(
    worktree_present: bool,
    branch_present: bool,
) -> String {
    session_finish_cleanup_started_payload_with_proof(worktree_present, branch_present, None)
}

pub(crate) fn session_finish_cleanup_started_payload_with_proof(
    worktree_present: bool,
    branch_present: bool,
    recovery_proof: Option<&FinishCleanupRecoveryProof>,
) -> String {
    json!({
        "worktree_present": worktree_present,
        "branch_present": branch_present,
        "recovery_proof": recovery_proof,
    })
    .to_string()
}

pub fn session_checkpoint_reanchored_payload(
    old_checkpoint: &str,
    new_checkpoint: &str,
    session_head: &str,
    plan_digest: &str,
    preservation_ref: &str,
) -> String {
    json!({
        "old_checkpoint": old_checkpoint,
        "new_checkpoint": new_checkpoint,
        "session_head": session_head,
        "plan_digest": plan_digest,
        "preservation_ref": preservation_ref,
    })
    .to_string()
}

/// Redacted durable handoff. Deliberately excludes the absolute worktree
/// path, task/command text, warnings, logs, diffs, and file contents.
pub fn session_finished_payload(report: &crate::broker::FinishReport) -> String {
    serde_json::to_string(&crate::broker::FinishHandoff::from(report))
        .expect("FinishHandoff contains only serializable fields")
}
