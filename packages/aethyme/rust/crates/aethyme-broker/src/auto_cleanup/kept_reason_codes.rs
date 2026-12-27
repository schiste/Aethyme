//! The stable code of each reason to keep a checkout.

use super::*;

/// Classify a keep reason into a stable code. The reasons are written by the
/// proofs above; an unrecognised one is `other`, never a removal.
pub fn kept_reason_code(reason: &str) -> &'static str {
    let reason = reason
        .strip_prefix("changed before removal: ")
        .unwrap_or(reason);
    const CODES: &[(&str, &str)] = &[
        // Ownership causes first: their reasons quote failed conditions such
        // as "the session is not closed" that later needles would misfile.
        (
            "device renumber re-proof refused",
            "ownership_reproof_refused",
        ),
        (
            OWNERSHIP_WITNESS_NEVER_RECORDED,
            "ownership_witness_missing",
        ),
        (OWNERSHIP_WITNESS_LEGACY, "ownership_witness_legacy"),
        (OWNERSHIP_ADOPTED_ONLY, "ownership_adopted_only"),
        (CHECKOUT_DIRECTORY_MISSING, "checkout_missing"),
        (
            "closed checkout cohort or ownership witness changed: cohort unavailable",
            "cohort_unavailable",
        ),
        (
            "ignored content requires explicit cleanup",
            "ignored_content",
        ),
        ("ignored-path classification", "ignored_content_unverified"),
        (
            "deleted with no recorded removal attempt",
            "unmarked_tracked_deletions",
        ),
        (
            "strict cleanup removes only pristine checkouts",
            "strict_tracked_deletions",
        ),
        ("uncommitted or untracked path", "uncommitted_changes"),
        ("is in progress", "operation_in_progress"),
        ("a stash was made", "stash"),
        ("closed-worktree grace period", "in_grace"),
        ("is still open", "session_open"),
        ("is open in this worktree", "session_open"),
        ("is not closed", "session_open"),
        (
            "not contained in the remote default branch",
            "not_contained",
        ),
        ("landing search hit its candidate cap", "not_contained"),
        ("containment could not be proved", "containment_unproven"),
        ("no fetched remote default branch", "no_remote_default"),
        ("pinned by [cleanup] keep", "pinned"),
        ("still holds", "lease_held"),
        ("lease liveness", "lease_held"),
        ("a gate may be running", "gate_running"),
        ("artifact producer", "artifact_use"),
        ("artifact-use", "artifact_use"),
        ("open file", "process_use"),
        ("spawn-time", "ownership_unproven"),
        ("broker-owned worktree", "ownership_unproven"),
        ("no recorded owner", "ownership_unproven"),
        ("primary checkout", "primary_checkout"),
        ("cleanup policy", "policy_changed"),
        ("could not be resolved", "inventory_unresolved"),
        ("removal failed", "removal_failed"),
    ];
    CODES
        .iter()
        .find(|(needle, _)| reason.contains(needle))
        .map_or("other", |(_, code)| code)
}
