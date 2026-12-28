//! The pure ownership re-proof verdict after a device renumber.

use super::*;

fn renumber_witnesses() -> (
    crate::events::SpawnedWorktreeInstanceWitness,
    crate::events::SpawnedWorktreeInstanceWitness,
) {
    let saved = crate::events::SpawnedWorktreeInstanceWitness {
        schema_version: 2,
        worktree_path: "/worktrees/task".into(),
        worktree_device: 5,
        worktree_inode: 101,
        git_pointer_device: 5,
        git_pointer_inode: 102,
        git_admin_path: "/repository/.git/worktrees/task".into(),
        git_admin_device: 6,
        git_admin_inode: 201,
        git_common_path: "/repository/.git".into(),
        git_common_device: 6,
        git_common_inode: 202,
        root_generation_sha256: Some("c".repeat(64)),
        volume_uuids: None,
    };
    let mut current = saved.clone();
    current.worktree_device += 10;
    current.git_pointer_device += 10;
    current.git_admin_device += 10;
    current.git_common_device += 10;
    (saved, current)
}

fn proven_renumber_evidence() -> RenumberReproofEvidence {
    RenumberReproofEvidence {
        origin_spawned: true,
        closed: true,
        session_path_matches: true,
        under_broker_root: true,
        common_dir_is_this_repository: true,
        registered: true,
        checkout_branch: Some("agent/task".into()),
        checkout_head: Some("1".repeat(40)),
        branch_tip: Some("1".repeat(40)),
        recorded_head: None,
    }
}

/// The re-proof refuses with `expected` after `mutate` breaks exactly one
/// condition of an otherwise proven renumber.
fn assert_renumber_refused(mutate: impl FnOnce(&mut RenumberReproofEvidence), expected: &str) {
    let (saved, current) = renumber_witnesses();
    let mut evidence = proven_renumber_evidence();
    assert_eq!(
        renumber_reproof_refusal(&saved, &current, "agent/task", &evidence),
        None,
        "the unbroken evidence must prove the renumber"
    );
    mutate(&mut evidence);
    let refusal = renumber_reproof_refusal(&saved, &current, "agent/task", &evidence);
    assert_eq!(refusal, Some(expected));
    let reason = format!(
        "closed checkout cohort or ownership witness changed: spawn-time worktree identity \
             device renumber re-proof refused: {expected}"
    );
    assert_eq!(kept_reason_code(&reason), "ownership_reproof_refused");
}

#[test]
fn renumber_reproof_accepts_only_unchanged_objects() {
    let (saved, mut current) = renumber_witnesses();
    let evidence = proven_renumber_evidence();
    assert_eq!(
        renumber_reproof_refusal(&saved, &current, "agent/task", &evidence),
        None
    );
    current.worktree_inode += 1;
    assert_eq!(
        renumber_reproof_refusal(&saved, &current, "agent/task", &evidence),
        Some(crate::events::IDENTITY_INODE_CHANGED)
    );
}

#[test]
fn renumber_reproof_requires_a_spawned_session() {
    assert_renumber_refused(
        |evidence| evidence.origin_spawned = false,
        "the session was not spawned by the broker",
    );
}

#[test]
fn renumber_reproof_requires_a_closed_session() {
    assert_renumber_refused(
        |evidence| evidence.closed = false,
        "the session is not closed",
    );
}

#[test]
fn renumber_reproof_requires_the_session_row_to_name_the_checkout() {
    assert_renumber_refused(
        |evidence| evidence.session_path_matches = false,
        "the session row names another path",
    );
}

#[test]
fn renumber_reproof_requires_the_broker_worktree_root() {
    assert_renumber_refused(
        |evidence| evidence.under_broker_root = false,
        "the checkout is not under the broker worktree root",
    );
}

#[test]
fn renumber_reproof_requires_the_git_pointer_into_this_repository() {
    assert_renumber_refused(
        |evidence| evidence.common_dir_is_this_repository = false,
        "the checkout's .git does not point into this repository",
    );
}

#[test]
fn renumber_reproof_requires_this_repository_to_register_the_checkout() {
    assert_renumber_refused(
        |evidence| evidence.registered = false,
        "this repository does not register the checkout",
    );
}

#[test]
fn renumber_reproof_requires_the_checkout_on_the_session_branch() {
    assert_renumber_refused(
        |evidence| evidence.checkout_branch = None,
        "the checkout is not on the session branch",
    );
    assert_renumber_refused(
        |evidence| evidence.checkout_branch = Some("agent/other".into()),
        "the checkout is not on the session branch",
    );
}

#[test]
fn renumber_reproof_requires_head_at_the_session_branch_tip() {
    assert_renumber_refused(
        |evidence| evidence.checkout_head = Some("2".repeat(40)),
        "the checkout HEAD is not the session branch tip",
    );
    assert_renumber_refused(
        |evidence| evidence.branch_tip = None,
        "the checkout HEAD is not the session branch tip",
    );
}

#[test]
fn ownership_reproof_names_the_reproof_that_held() {
    use crate::events::{IDENTITY_VOLUME_UUID_DIFFERS, IDENTITY_VOLUME_UUID_UNAVAILABLE};
    let decide = |saved: &crate::events::SpawnedWorktreeInstanceWitness,
                  current: &crate::events::SpawnedWorktreeInstanceWitness,
                  evidence: &RenumberReproofEvidence| {
        ownership_reproof_decision(saved, current, "agent/task", evidence)
    };
    let (saved, current) = renumber_witnesses();
    let evidence = proven_renumber_evidence();
    assert_eq!(
        decide(&saved, &current, &evidence),
        Ok(OWNERSHIP_REPROOF_DEVICE_RENUMBER)
    );
    // Recorded volume UUIDs that still match after every object's device
    // was renumbered.
    let mut saved_uuid = saved.clone();
    saved_uuid.schema_version = 3;
    saved_uuid.volume_uuids = Some(crate::events::SpawnedWorktreeVolumeUuids {
        worktree: [1; 16],
        git_pointer: [1; 16],
        git_admin: [2; 16],
        git_common: [2; 16],
    });
    let mut current_uuid = current.clone();
    current_uuid.schema_version = 3;
    current_uuid.volume_uuids = saved_uuid.volume_uuids.clone();
    assert_eq!(
        decide(&saved_uuid, &current_uuid, &evidence),
        Ok(OWNERSHIP_REPROOF_VOLUME_UUID)
    );
    // A UUID match is not authority on its own: the Git half applies.
    let mut detached = evidence.clone();
    detached.checkout_branch = None;
    assert_eq!(
        decide(&saved_uuid, &current_uuid, &detached),
        Err("the checkout is not on the session branch")
    );
    let mut moved = evidence.clone();
    moved.branch_tip = Some("2".repeat(40));
    assert_eq!(
        decide(&saved_uuid, &current_uuid, &moved),
        Err("the checkout HEAD is not the session branch tip")
    );
    let mut unregistered = evidence.clone();
    unregistered.registered = false;
    assert_eq!(
        decide(&saved_uuid, &current_uuid, &unregistered),
        Err(REGISTRATION_REFUSAL)
    );
    let mut other_volume = current_uuid.clone();
    other_volume.volume_uuids.as_mut().unwrap().worktree = [9; 16];
    assert_eq!(
        decide(&saved_uuid, &other_volume, &evidence),
        Err(IDENTITY_VOLUME_UUID_DIFFERS)
    );
    // Today's observation without UUIDs (an unknown platform).
    assert_eq!(
        decide(&saved_uuid, &current, &evidence),
        Err(IDENTITY_VOLUME_UUID_UNAVAILABLE)
    );
    assert_eq!(
        decide(&saved, &saved, &evidence),
        Err(REPROOF_NOTHING_TO_REPROVE)
    );
}

/// In production `HEAD` is a symbolic ref to the session branch, so the
/// checkout head and the branch tip always agree; only a recorded commit
/// can notice the branch moved since the broker recorded it.
#[test]
fn ownership_reproof_binds_head_to_the_recorded_commit() {
    let (saved, current) = renumber_witnesses();
    let mut evidence = proven_renumber_evidence();
    evidence.checkout_head = Some("3".repeat(40));
    evidence.branch_tip = Some("3".repeat(40));
    assert_eq!(
        ownership_reproof_decision(&saved, &current, "agent/task", &evidence),
        Ok(OWNERSHIP_REPROOF_DEVICE_RENUMBER),
        "without a recorded commit the branch condition alone applies"
    );
    evidence.recorded_head = Some("3".repeat(40));
    assert_eq!(
        ownership_reproof_decision(&saved, &current, "agent/task", &evidence),
        Ok(OWNERSHIP_REPROOF_DEVICE_RENUMBER)
    );
    evidence.recorded_head = Some("1".repeat(40));
    assert_eq!(
        ownership_reproof_decision(&saved, &current, "agent/task", &evidence),
        Err(REPROOF_HEAD_MOVED),
        "the branch and HEAD moved together past the recorded commit"
    );
}

#[test]
fn the_final_guard_accepts_only_the_cohorts_own_reproof() {
    let (saved, current) = renumber_witnesses();
    assert!(cohort_identity_still_holds(None, &saved, &saved));
    assert!(cohort_identity_still_holds(
        Some(OWNERSHIP_REPROOF_DEVICE_RENUMBER),
        &saved,
        &current
    ));
    // A cohort proven exactly, then a renumber before unlink.
    assert!(!cohort_identity_still_holds(None, &saved, &current));
    // A re-proven cohort, then another object at the path.
    let mut replaced = current.clone();
    replaced.worktree_inode += 1;
    assert!(!cohort_identity_still_holds(
        Some(OWNERSHIP_REPROOF_DEVICE_RENUMBER),
        &saved,
        &replaced
    ));
    // A device-renumber cohort against a volume-UUID observation, and
    // the reverse.
    let uuids = crate::events::SpawnedWorktreeVolumeUuids {
        worktree: [1; 16],
        git_pointer: [1; 16],
        git_admin: [2; 16],
        git_common: [2; 16],
    };
    let mut saved_uuid = saved.clone();
    saved_uuid.schema_version = 3;
    saved_uuid.volume_uuids = Some(uuids.clone());
    let mut current_uuid = current.clone();
    current_uuid.schema_version = 3;
    current_uuid.volume_uuids = Some(uuids);
    assert_eq!(
        saved_uuid.compare_checkout_identity(&current_uuid),
        crate::events::CheckoutIdentityMatch::VolumeUuid
    );
    assert!(!cohort_identity_still_holds(
        Some(OWNERSHIP_REPROOF_VOLUME_UUID),
        &saved,
        &current
    ));
    // A schema-3 witness matches by UUID exactly, so the volume-UUID
    // kind is checked through a legacy-shaped record here.
    let mut legacy_saved = saved_uuid.clone();
    legacy_saved.schema_version = 2;
    legacy_saved.volume_uuids = None;
    assert!(!cohort_identity_still_holds(
        Some(OWNERSHIP_REPROOF_VOLUME_UUID),
        &legacy_saved,
        &current_uuid
    ));
    assert!(cohort_identity_still_holds(
        Some(OWNERSHIP_REPROOF_DEVICE_RENUMBER),
        &legacy_saved,
        &current_uuid
    ));
}

#[test]
fn every_ownership_reproof_refusal_has_its_own_counter() {
    let table = OWNERSHIP_REPROOF_REFUSAL_COUNTERS;
    let reasons = table
        .iter()
        .map(|(reason, _)| *reason)
        .collect::<std::collections::BTreeSet<_>>();
    let counters = table
        .iter()
        .map(|(_, counter)| *counter)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(reasons.len(), table.len(), "reasons are distinct");
    assert_eq!(counters.len(), table.len(), "counters are distinct");
    for (reason, counter) in table {
        assert_eq!(ownership_reproof_refusal_counter(reason), *counter);
        assert!(
            counter.starts_with("ownership_reproof_refused_"),
            "{counter}"
        );
        assert_ne!(*counter, "ownership_reproof_refused_other");
    }
    assert_eq!(
        ownership_reproof_refusal_counter("an unlisted reason"),
        "ownership_reproof_refused_other"
    );
}

#[test]
fn ownership_keep_reasons_have_their_own_codes() {
    for (reason, code) in [
        (
            "closed checkout cohort or ownership witness changed: spawn-time worktree \
                 instance witness was never recorded for session 7; inspect it",
            "ownership_witness_missing",
        ),
        (
            "closed checkout cohort or ownership witness changed: spawn-time worktree \
                 instance witness is a legacy record without a spawn generation (schema 1)",
            "ownership_witness_legacy",
        ),
        (
            "no matching spawn-time worktree instance witness: only adopted sessions use \
                 this checkout, so the broker cannot prove it created it",
            "ownership_adopted_only",
        ),
        (
            "not a readable broker-owned worktree: the checkout directory no longer exists",
            "checkout_missing",
        ),
        (
            "closed checkout cohort or ownership witness changed: cohort unavailable \
                 (index_changed)",
            "cohort_unavailable",
        ),
        (
            "no matching spawn-time worktree instance witness",
            "ownership_unproven",
        ),
    ] {
        assert_eq!(kept_reason_code(reason), code, "{reason}");
    }
}
