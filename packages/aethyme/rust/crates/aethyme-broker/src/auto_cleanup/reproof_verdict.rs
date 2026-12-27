//! Whether a renumbered or legacy ownership proof may be renewed.

use super::*;

/// Refusal of a finish orphan recovery proof saved without volume UUIDs:
/// Git has already deregistered the checkout, so the registration half of
/// the re-proof cannot be made.
pub(crate) const REPROOF_ORPHAN_LEGACY_PROOF: &str =
    "a finish proof without volume UUIDs cannot be re-proven after Git deregistered the checkout";

/// Every ownership re-proof refusal reason and the counter it adds, so each
/// refusal is countable on its own.
pub(super) const OWNERSHIP_REPROOF_REFUSAL_COUNTERS: &[(&str, &str)] = &[
    (
        crate::events::IDENTITY_SAVED_UNSUPPORTED,
        "ownership_reproof_refused_saved_unsupported",
    ),
    (
        crate::events::IDENTITY_CURRENT_UNSUPPORTED,
        "ownership_reproof_refused_current_unsupported",
    ),
    (
        crate::events::IDENTITY_PATH_CHANGED,
        "ownership_reproof_refused_path_changed",
    ),
    (
        crate::events::IDENTITY_GENERATION_CHANGED,
        "ownership_reproof_refused_generation_changed",
    ),
    (
        crate::events::IDENTITY_INODE_CHANGED,
        "ownership_reproof_refused_inode_changed",
    ),
    (
        crate::events::IDENTITY_VOLUME_UUID_DIFFERS,
        "ownership_reproof_refused_volume_uuid_differs",
    ),
    (
        crate::events::IDENTITY_VOLUME_UUID_UNAVAILABLE,
        "ownership_reproof_refused_volume_uuid_unavailable",
    ),
    (
        crate::events::IDENTITY_DEVICE_SHARING_CHANGED,
        "ownership_reproof_refused_device_sharing_changed",
    ),
    (
        REPROOF_NOTHING_TO_REPROVE,
        "ownership_reproof_refused_nothing_to_reprove",
    ),
    (REPROOF_NOT_SPAWNED, "ownership_reproof_refused_not_spawned"),
    (REPROOF_NOT_CLOSED, "ownership_reproof_refused_not_closed"),
    (
        REPROOF_SESSION_PATH,
        "ownership_reproof_refused_session_path",
    ),
    (
        REPROOF_OUTSIDE_BROKER_ROOT,
        "ownership_reproof_refused_outside_broker_root",
    ),
    (
        REPROOF_OTHER_REPOSITORY,
        "ownership_reproof_refused_other_repository",
    ),
    (
        REGISTRATION_REFUSAL,
        "ownership_reproof_refused_not_registered",
    ),
    (
        REPROOF_NOT_ON_SESSION_BRANCH,
        "ownership_reproof_refused_not_on_session_branch",
    ),
    (
        REPROOF_HEAD_NOT_BRANCH_TIP,
        "ownership_reproof_refused_head_not_branch_tip",
    ),
    (REPROOF_HEAD_MOVED, "ownership_reproof_refused_head_moved"),
    (
        REPROOF_ORPHAN_LEGACY_PROOF,
        "ownership_reproof_refused_orphan_legacy_proof",
    ),
];

/// The counter of one re-proof refusal reason.
pub(crate) fn ownership_reproof_refusal_counter(reason: &str) -> &'static str {
    OWNERSHIP_REPROOF_REFUSAL_COUNTERS
        .iter()
        .find(|(known, _)| *known == reason)
        .map_or("ownership_reproof_refused_other", |(_, counter)| counter)
}

/// Keep-reason phrase for a spawned row that never persisted a witness.
pub(super) const OWNERSHIP_WITNESS_NEVER_RECORDED: &str =
    "spawn-time worktree instance witness was never recorded";

/// Keep-reason phrase for a schema-1 witness, which has no spawn generation.
pub(super) const OWNERSHIP_WITNESS_LEGACY: &str =
    "spawn-time worktree instance witness is a legacy record without a spawn generation";

/// Keep-reason phrase for a checkout only adopted sessions use.
pub(super) const OWNERSHIP_ADOPTED_ONLY: &str = "only adopted sessions use this checkout";

/// Keep-reason phrase for a closed checkout whose directory is gone.
pub(super) const CHECKOUT_DIRECTORY_MISSING: &str = "the checkout directory no longer exists";

/// What the device-renumber re-proof observes beyond the two witnesses. Each
/// field is one condition, gathered by
/// [`Broker::renumbered_witness_reproof`]; [`renumber_reproof_refusal`]
/// decides.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RenumberReproofEvidence {
    /// The session row was created by `start` (origin `spawned`).
    pub origin_spawned: bool,
    /// The session row is closed and its checkout not yet cleaned.
    pub closed: bool,
    /// The session row names this exact checkout path.
    pub session_path_matches: bool,
    /// The checkout sits directly under the broker-owned worktree root and
    /// its Git common directory is this repository's
    /// ([`Broker::is_broker_owned_worktree_checked`]).
    pub under_broker_root: bool,
    /// The live `.git` pointer resolves into this repository's common
    /// directory.
    pub common_dir_is_this_repository: bool,
    /// This repository registers the checkout: its Git admin directory is
    /// `<common>/worktrees/<name>` and that registration's `gitdir` names the
    /// checkout's own `.git` file, the record `git worktree list` reads. A
    /// registration whose `gitdir` target is gone (prunable) is not one.
    pub registered: bool,
    /// The branch the registration's `HEAD` has checked out.
    pub checkout_branch: Option<String>,
    /// The commit that `HEAD` resolves to through this repository's refs.
    pub checkout_head: Option<String>,
    /// The tip of `refs/heads/<session branch>` in this repository. When
    /// `HEAD` is a symbolic ref to that branch, both resolve the same ref, so
    /// this alone only proves the branch resolves to a commit.
    pub branch_tip: Option<String>,
    /// A commit the broker recorded for this checkout before the identity
    /// changed (the finish recovery proof's head), when one exists. `HEAD`
    /// must still be that commit. Witness lanes have no such record.
    pub recorded_head: Option<String>,
}

pub(super) const REGISTRATION_REFUSAL: &str = "this repository does not register the checkout";

pub(super) const REPROOF_NOTHING_TO_REPROVE: &str =
    "the identity matches exactly, so nothing was re-proven";

const REPROOF_NOT_SPAWNED: &str = "the session was not spawned by the broker";

const REPROOF_NOT_CLOSED: &str = "the session is not closed";

const REPROOF_SESSION_PATH: &str = "the session row names another path";

const REPROOF_OUTSIDE_BROKER_ROOT: &str = "the checkout is not under the broker worktree root";

const REPROOF_OTHER_REPOSITORY: &str = "the checkout's .git does not point into this repository";

const REPROOF_NOT_ON_SESSION_BRANCH: &str = "the checkout is not on the session branch";

const REPROOF_HEAD_NOT_BRANCH_TIP: &str = "the checkout HEAD is not the session branch tip";

pub(super) const REPROOF_HEAD_MOVED: &str =
    "the checkout HEAD moved from the commit the broker recorded";

/// Decide the device-renumber re-proof. `None` means every condition holds;
/// otherwise the first failed condition, which keeps the checkout.
#[cfg(test)]
pub(crate) fn renumber_reproof_refusal(
    saved: &crate::events::SpawnedWorktreeInstanceWitness,
    current: &crate::events::SpawnedWorktreeInstanceWitness,
    session_branch: &str,
    evidence: &RenumberReproofEvidence,
) -> Option<&'static str> {
    ownership_reproof_decision(saved, current, session_branch, evidence).err()
}

/// Decide the ownership re-proof every deletion lane shares. On success,
/// the re-proof that held ([`OWNERSHIP_REPROOF_DEVICE_RENUMBER`] for a
/// record saved without volume UUIDs, [`OWNERSHIP_REPROOF_VOLUME_UUID`] when
/// every recorded UUID still matches); otherwise the first failed condition,
/// which keeps the checkout. An exact identity is refused here because it
/// needs no re-proof: callers compare exactly first.
pub(crate) fn ownership_reproof_decision(
    saved: &crate::events::SpawnedWorktreeInstanceWitness,
    current: &crate::events::SpawnedWorktreeInstanceWitness,
    session_branch: &str,
    evidence: &RenumberReproofEvidence,
) -> Result<&'static str, &'static str> {
    use crate::events::CheckoutIdentityMatch;
    let reproof = match saved.compare_checkout_identity(current) {
        CheckoutIdentityMatch::DeviceRenumber => OWNERSHIP_REPROOF_DEVICE_RENUMBER,
        CheckoutIdentityMatch::VolumeUuid => OWNERSHIP_REPROOF_VOLUME_UUID,
        CheckoutIdentityMatch::Exact => return Err(REPROOF_NOTHING_TO_REPROVE),
        CheckoutIdentityMatch::Differs(condition) => return Err(condition),
    };
    if !evidence.origin_spawned {
        return Err(REPROOF_NOT_SPAWNED);
    }
    if !evidence.closed {
        return Err(REPROOF_NOT_CLOSED);
    }
    if !evidence.session_path_matches {
        return Err(REPROOF_SESSION_PATH);
    }
    if !evidence.under_broker_root {
        return Err(REPROOF_OUTSIDE_BROKER_ROOT);
    }
    if !evidence.common_dir_is_this_repository {
        return Err(REPROOF_OTHER_REPOSITORY);
    }
    if !evidence.registered {
        return Err(REGISTRATION_REFUSAL);
    }
    if session_branch.is_empty() || evidence.checkout_branch.as_deref() != Some(session_branch) {
        return Err(REPROOF_NOT_ON_SESSION_BRANCH);
    }
    match (&evidence.checkout_head, &evidence.branch_tip) {
        (Some(head), Some(tip)) if !head.is_empty() && head == tip => {}
        _ => return Err(REPROOF_HEAD_NOT_BRANCH_TIP),
    }
    match &evidence.recorded_head {
        Some(recorded) if evidence.checkout_head.as_ref() != Some(recorded) => {
            Err(REPROOF_HEAD_MOVED)
        }
        _ => Ok(reproof),
    }
}

/// Why a device-renumber re-proof did not authorize a reclaim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReproofFailure {
    /// A condition failed: keep the checkout, with this reason.
    Refused(String),
    /// Evidence could not be gathered in time (a bounded Git call ran out
    /// or failed): judge it again later, never as a refusal.
    Unavailable(String),
}
