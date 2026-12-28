//! The closed sessions that name one checkout, and the index that finds them.

use super::*;

#[test]
fn readonly_artifact_cohort_lookup_does_not_advance_the_index() {
    let (_owner, _storage, mut broker, session) = retirement_fixture();
    let worktree = PathBuf::from(&session.worktree_path);
    broker
        .close_abandoning_unpushed(session.id, "read-only cohort fixture")
        .unwrap();

    let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
    let before = broker
        .store()
        .cleanup_cohort_scan_state(namespace)
        .unwrap()
        .map(|state| {
            (
                state.revision,
                state.after_session_id,
                state.complete,
                state.alias_refresh_generation,
            )
        });
    let result = broker
        .closed_artifact_checkout_cohort_for_session_readonly(session.id, &worktree, None)
        .unwrap();
    if before.as_ref().map(|state| state.2) != Some(true) {
        let expected = if before.is_none() {
            ClosedArtifactCheckoutCohortUnavailableReason::IndexMissing
        } else {
            ClosedArtifactCheckoutCohortUnavailableReason::IndexIncomplete
        };
        assert!(matches!(
            result,
            ClosedArtifactCheckoutCohortResolution::Unavailable(reason)
                if reason == expected
        ));
    }
    let after = broker
        .store()
        .cleanup_cohort_scan_state(namespace)
        .unwrap()
        .map(|state| {
            (
                state.revision,
                state.after_session_id,
                state.complete,
                state.alias_refresh_generation,
            )
        });
    assert_eq!(after, before);
}

#[test]
fn removed_spawn_history_does_not_block_a_fresh_instance_at_the_same_path() {
    let (_owner, _storage, mut broker, first) = retirement_fixture();
    let old_witness = broker
        .store()
        .spawned_worktree_instance_witness(first.id)
        .unwrap()
        .unwrap();
    let report = broker.finish(first.id).unwrap();
    assert!(report.cleanup.completed && report.cleanup.worktree_removed);
    let alias = broker.store().session(first.id).unwrap();
    let handoff = broker.latest_handoff_for_session(first.id).unwrap();
    // A fresh instance at the same path, as adoption makes.
    let reuse = crate::start_reservation::AllowRecordedPathReuse::enter();
    let mut current = broker.start_worktree("retirement fixture", None).unwrap();
    drop(reuse);
    assert_eq!(current.worktree_path, first.worktree_path);
    // Declare strict temporal ordering without relying on clock resolution.
    // Real handoffs at a tied timestamp conservatively remain blockers.
    current.created_at = current.created_at.max(handoff.recorded_at + 1);
    let connection = rusqlite::Connection::open(broker.store().db_path()).unwrap();
    connection
        .execute(
            "UPDATE sessions SET created_at = ?1 WHERE id = ?2",
            rusqlite::params![current.created_at, current.id],
        )
        .unwrap();
    broker
        .close_abandoning_unpushed(current.id, "path reuse regression fixture")
        .unwrap();
    let path = PathBuf::from(&current.worktree_path);
    let fresh = GitRepo::discover(&path)
        .unwrap()
        .spawned_worktree_instance_witness()
        .unwrap();
    // Recycled filesystem identities must remain blocked. Do not make
    // this regression depend on a filesystem's inode allocator.
    let reused_all_identities = (old_witness.worktree_device, old_witness.worktree_inode)
        == (fresh.worktree_device, fresh.worktree_inode)
        && (
            old_witness.git_pointer_device,
            old_witness.git_pointer_inode,
        ) == (fresh.git_pointer_device, fresh.git_pointer_inode)
        && (old_witness.git_admin_device, old_witness.git_admin_inode)
            == (fresh.git_admin_device, fresh.git_admin_inode);
    broker.refresh_cleanup_cohort_aliases(None).unwrap();
    let cohort = broker
        .closed_artifact_checkout_cohort_for_session(current.id, &path, None)
        .unwrap();
    assert_eq!(cohort.is_some(), !reused_all_identities);
    if let Some(cohort) = cohort {
        assert_eq!(cohort.session_ids(), vec![current.id]);
        assert!(cohort.matches_checkout_instance(&GitRepo::discover(&path).unwrap()));
    }
    // Declare a distinct old inode for the pure proof matrix, independent
    // of the allocator behavior exercised by the integration fixture.
    let mut old_witness = old_witness;
    old_witness.worktree_inode = fresh.worktree_inode ^ 1;
    assert!(proves_removed_historical_instance(
        &alias,
        &current,
        &old_witness,
        &fresh,
        &handoff
    ));

    let rejects = |old: &Session,
                   new: &Session,
                   previous: &crate::events::SpawnedWorktreeInstanceWitness,
                   fresh: &crate::events::SpawnedWorktreeInstanceWitness,
                   proof: &crate::SessionHandoffReport| {
        assert!(!proves_removed_historical_instance(
            old, new, previous, fresh, proof
        ));
    };
    let mut bad = alias.clone();
    bad.cleanup_state = SessionCleanupState::Closed;
    rejects(&bad, &current, &old_witness, &fresh, &handoff);
    let mut bad = alias.clone();
    bad.origin = SessionOrigin::Adopted;
    rejects(&bad, &current, &old_witness, &fresh, &handoff);
    let mut bad = current.clone();
    bad.created_at = handoff.recorded_at;
    rejects(&alias, &bad, &old_witness, &fresh, &handoff);
    let mut bad = handoff.clone();
    bad.handoff.cleanup.worktree_removed = false;
    rejects(&alias, &current, &old_witness, &fresh, &bad);
    let mut bad = handoff.clone();
    bad.handoff.cleanup.completed = false;
    rejects(&alias, &current, &old_witness, &fresh, &bad);
    let mut bad = handoff.clone();
    bad.handoff.cleanup.kept = true;
    rejects(&alias, &current, &old_witness, &fresh, &bad);
    let mut bad = handoff.clone();
    bad.handoff.cleanup.recovery_action = Some("inspect residue".into());
    rejects(&alias, &current, &old_witness, &fresh, &bad);
    let mut bad = old_witness.clone();
    bad.schema_version = 1;
    rejects(&alias, &current, &bad, &fresh, &handoff);
    let mut bad = old_witness.clone();
    bad.root_generation_sha256 = Some("A".repeat(64));
    rejects(&alias, &current, &bad, &fresh, &handoff);
    let mut bad = old_witness.clone();
    bad.root_generation_sha256 = None;
    rejects(&alias, &current, &bad, &fresh, &handoff);
    let mut bad = old_witness.clone();
    bad.root_generation_sha256 = fresh.root_generation_sha256.clone();
    rejects(&alias, &current, &bad, &fresh, &handoff);
    let mut bad = old_witness.clone();
    bad.git_common_inode += 1;
    rejects(&alias, &current, &bad, &fresh, &handoff);
    let mut bad = old_witness.clone();
    bad.git_admin_inode = fresh.git_admin_inode;
    bad.git_pointer_inode = fresh.git_pointer_inode;
    bad.worktree_inode = fresh.worktree_inode;
    rejects(&alias, &current, &bad, &fresh, &handoff);
    bad.worktree_device = fresh.worktree_device + 1;
    if bad.volume_uuids.is_some() {
        rejects(&alias, &current, &bad, &fresh, &handoff);
        bad.worktree_inode = fresh.worktree_inode + 1;
    }
    assert!(
        proves_removed_historical_instance(&alias, &current, &bad, &fresh, &handoff),
        "a different object is required; a saved UUID makes mount-number drift insufficient"
    );
}

#[test]
fn indexed_alias_lap_reuses_900_history_and_drains_removed_checkout_delta() {
    let (_owner, _storage, mut broker, first) = retirement_fixture();
    let first_path = PathBuf::from(&first.worktree_path);
    broker
        .close_abandoning_unpushed(first.id, "bounded cohort fixture")
        .unwrap();
    let second = broker
        .start_worktree("second bounded cohort fixture", None)
        .unwrap();
    let second_path = PathBuf::from(&second.worktree_path);
    broker
        .close_abandoning_unpushed(second.id, "bounded cohort fixture")
        .unwrap();

    for session_id in [first.id, second.id] {
        assert!(
            broker
                .store()
                .spawned_worktree_instance_witness(session_id)
                .unwrap()
                .is_some(),
            "the two real worktrees must retain their spawn-time witnesses"
        );
    }
    let mut connection = rusqlite::Connection::open(broker.store().db_path()).unwrap();
    connection
        .execute(
            "UPDATE sessions SET status = 'cleaned' WHERE id = ?1",
            [first.id],
        )
        .unwrap();

    let legacy_path = broker.main_root().parent().unwrap().join("legacy-history");
    std::fs::create_dir_all(&legacy_path).unwrap();
    let tx = connection.transaction().unwrap();
    for index in 0..900 {
        tx.execute(
            "INSERT INTO sessions (
                     worktree_path, branch, origin, status, cleanup_state, closed_at,
                     created_at, updated_at, last_activity_at
                 ) VALUES (?1, ?2, 'adopted', 'cleaned', 'closed', 1, 1, 1, 1)",
            rusqlite::params![
                legacy_path.to_string_lossy(),
                format!("agent/legacy-{index}")
            ],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    // Model rows that predate the index: the first lap must walk the
    // complete high-water set rather than treating trigger dirties as it.
    connection
        .execute("DELETE FROM cleanup_cohort_dirty_sessions", [])
        .unwrap();

    let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
    let initial = broker
        .refresh_cleanup_cohort_aliases(None)
        .unwrap()
        .unwrap();
    assert!(initial.complete);
    assert_eq!(initial.high_water_session_id - initial.after_session_id, 0);
    assert_eq!(initial.alias_refresh_generation, 1);
    let indexed_row_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM cleanup_cohort_scan_rows WHERE namespace = ?1",
            [namespace],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        indexed_row_count, 902,
        "900 history rows plus two live fixtures"
    );
    assert_eq!(
        broker
            .store()
            .cleanup_cohort_scan_state(namespace)
            .unwrap()
            .unwrap()
            .pending_dirty_rows,
        0
    );

    let first_cohort = broker
        .closed_artifact_checkout_cohort_for_session(first.id, &first_path, None)
        .unwrap()
        .unwrap();
    assert_eq!(first_cohort.session_ids(), vec![first.id]);
    let second_cohort = broker
        .closed_artifact_checkout_cohort_for_session(second.id, &second_path, None)
        .unwrap()
        .unwrap();
    assert_eq!(second_cohort.session_ids(), vec![second.id]);
    let before_delta = broker
        .store()
        .cleanup_cohort_scan_state(namespace)
        .unwrap()
        .unwrap();
    assert_eq!(
        before_delta.alias_refresh_generation, initial.alias_refresh_generation,
        "per-candidate proofs consume the same completed alias lap"
    );

    connection
        .execute(
            "UPDATE sessions SET status = 'cleaned', cleanup_state = 'cleaned'
                 WHERE id = ?1",
            [first.id],
        )
        .unwrap();
    let after_removal = broker
        .refresh_cleanup_cohort_aliases(None)
        .unwrap()
        .unwrap();
    assert!(after_removal.complete);
    assert_eq!(
        after_removal.generation, initial.generation,
        "a successful removal refreshes only dirty rows, not 900 historical rows"
    );
    assert_eq!(
        after_removal.alias_refresh_generation,
        initial.alias_refresh_generation
    );
    assert!(after_removal.progress_sequence > before_delta.progress_sequence);
    let still_retained = broker
        .closed_artifact_checkout_cohort_for_session(second.id, &second_path, None)
        .unwrap()
        .unwrap();
    assert_eq!(still_retained.session_ids(), vec![second.id]);
    assert!(still_retained.owner_witness().is_some());
}

#[cfg(target_os = "macos")]
#[test]
fn closed_cohort_accepts_remounted_git_volume_with_spawn_time_uuid() {
    let (_owner, _storage, mut broker, session) = retirement_fixture();
    broker
        .close_abandoning_unpushed(session.id, "remount fixture")
        .unwrap();
    let mut saved = broker
        .store()
        .spawned_worktree_instance_witness(session.id)
        .unwrap()
        .expect("macOS spawn captures a volume witness");
    assert_eq!(saved.schema_version, 3);
    saved.git_admin_device += 1;
    saved.git_common_device += 1;
    let connection = rusqlite::Connection::open(broker.store().db_path()).unwrap();
    connection
        .execute(
            "UPDATE spawned_worktree_instances SET witness_json = ?2 WHERE session_id = ?1",
            rusqlite::params![session.id, serde_json::to_string(&saved).unwrap()],
        )
        .unwrap();
    while !broker
        .refresh_cleanup_cohort_aliases(None)
        .unwrap()
        .unwrap()
        .complete
    {}
    let path = PathBuf::from(&session.worktree_path);
    let cohort = broker
        .closed_artifact_checkout_cohort_for_session(session.id, &path, None)
        .unwrap()
        .expect("stable saved UUID permits a changed mount device number");
    assert_eq!(cohort.owner_session_id(), session.id);
    let checkout = GitRepo::discover(&path).unwrap();
    assert!(
        cohort.matches_checkout_instance(&checkout),
        "final mutation guard accepts the same stable instance"
    );

    std::fs::write(
        broker.main_root().join(".aethyme/broker.toml"),
        "[retention]\nclosed_worktree_grace_hours = 0\n",
    )
    .unwrap();
    let closed = broker.store().session(session.id).unwrap();
    let group = AutoCleanupCheckoutGroup {
        worktree: path.clone(),
        sessions: vec![closed],
        complete: true,
        cursor_session_id: session.id,
    };
    let candidate = match broker
        .auto_cleanup_candidate_for_group(&group, &[], &[], None)
        .unwrap()
    {
        AutoCleanupGroupInspection::Candidate(candidate) => candidate,
        _ => panic!("same stable instance must remain a cleanup candidate"),
    };
    assert!(
        candidate
            .spawned_instance_witness
            .as_ref()
            .unwrap()
            .matches_current_instance(&checkout.spawned_worktree_instance_witness().unwrap())
    );
    let head = checkout.head_commit().unwrap();
    let upstream = ("main".into(), head.clone());
    let proof = ContainmentProof {
        head: head.clone(),
        containing_commit: head,
        proof: "fixture unchanged HEAD".into(),
        interrupted_removal_deletions: 0,
        ownership_reproof: None,
    };
    let mut lease_process_table = LeaseProcessTableSnapshot::default();
    let verdict = broker.auto_cleanup_verdict(
        &candidate,
        &AutoCleanupPolicy::default(),
        &upstream,
        AutoCleanupVerdictOptions {
            deep: false,
            deadline: None,
            selected: Some(&proof),
            lease_process_table: &mut lease_process_table,
            gate_witnesses: &mut GateWitnessSnapshot::default(),
            live_index: None,
        },
    );
    assert!(
        verdict.is_ok(),
        "final ownership proof must accept remount: {verdict:?}"
    );

    saved.volume_uuids.as_mut().unwrap().git_common = [0x7f; 16];
    connection
        .execute(
            "UPDATE spawned_worktree_instances SET witness_json = ?2 WHERE session_id = ?1",
            rusqlite::params![session.id, serde_json::to_string(&saved).unwrap()],
        )
        .unwrap();
    assert!(
        broker
            .closed_artifact_checkout_cohort_for_session(session.id, &path, None)
            .unwrap()
            .is_none(),
        "another volume must remain protected"
    );
    saved.schema_version = 2;
    saved.volume_uuids = None;
    connection
        .execute(
            "UPDATE spawned_worktree_instances SET witness_json = ?2 WHERE session_id = ?1",
            rusqlite::params![session.id, serde_json::to_string(&saved).unwrap()],
        )
        .unwrap();
    assert!(
        broker
            .closed_artifact_checkout_cohort_for_session(session.id, &path, None)
            .unwrap()
            .is_none(),
        "legacy device drift cannot be upgraded from current observations"
    );
}

#[test]
fn apply_refuses_raw_checkout_path_retargeted_to_candidate_without_db_change() {
    use std::os::unix::fs::symlink;

    let (_owner, _storage, mut broker, session) = retirement_fixture();
    let candidate_path = PathBuf::from(&session.worktree_path);
    broker
        .close_abandoning_unpushed(session.id, "filesystem alias fixture")
        .unwrap();
    let unrelated_path = broker
        .main_root()
        .parent()
        .unwrap()
        .join("ordinary-checkout");
    std::fs::create_dir_all(&unrelated_path).unwrap();
    let connection = rusqlite::Connection::open(broker.store().db_path()).unwrap();
    connection
        .execute(
            "INSERT INTO sessions (
                     worktree_path, branch, origin, status, cleanup_state, closed_at,
                     created_at, updated_at, last_activity_at
                 ) VALUES (?1, 'agent/unrelated', 'adopted', 'cleaned', 'closed', 1, 1, 1, 1)",
            [unrelated_path.to_string_lossy().as_ref()],
        )
        .unwrap();
    let unrelated_id = connection.last_insert_rowid();
    let initial = broker
        .refresh_cleanup_cohort_aliases(None)
        .unwrap()
        .unwrap();
    assert!(initial.complete);
    let indexed_identity = broker
        .store()
        .cleanup_cohort_indexed_rows_page(
            crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
            0,
            32,
        )
        .unwrap();
    let unrelated_text = unrelated_path.to_string_lossy();
    assert!(indexed_identity.iter().any(|row| {
        row.raw_path.as_str() == unrelated_text.as_ref()
            && row.canonical_path.as_str() == unrelated_text.as_ref()
    }));

    let moved_path = unrelated_path.with_file_name("ordinary-checkout-moved");
    std::fs::rename(&unrelated_path, &moved_path).unwrap();
    symlink(&candidate_path, &unrelated_path).unwrap();

    let owner = broker.store().session(session.id).unwrap();
    let witness = broker
        .store()
        .spawned_worktree_instance_witness(session.id)
        .unwrap();
    let candidate = AutoCleanupCandidate {
        worktree: candidate_path.clone(),
        spawned_owner: owner.clone(),
        spawned_instance_witness: witness,
        sessions: vec![owner],
    };
    let plan = AutoCleanupPlan {
        report: AutoCleanupReport {
            enabled: true,
            ..AutoCleanupReport::default()
        },
        policy: AutoCleanupPolicy::default(),
        upstream: Some(("origin/main".into(), "fixture-head".into())),
        selected: vec![(
            candidate,
            ContainmentProof {
                head: "fixture-head".into(),
                containing_commit: "fixture-head".into(),
                proof: "test proof, never reached".into(),
                interrupted_removal_deletions: 0,
                ownership_reproof: None,
            },
        )],
        deadline: None,
        alias_refresh_generation: Some(initial.alias_refresh_generation),
        bound_revalidation: false,
    };
    let report = broker.auto_cleanup_apply(plan).unwrap();
    assert_eq!(report.removed.len(), 0);
    assert_eq!(report.deferred, 1);
    assert!(
        candidate_path.is_dir(),
        "unexpected alias must keep the checkout"
    );
    assert!(
        report
            .kept
            .iter()
            .any(|kept| kept.reason.contains("registered checkout paths changed")),
        "the apply report should explain why the selected checkout was retained"
    );
    let invalidated = broker
        .store()
        .cleanup_cohort_scan_state(crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE)
        .unwrap()
        .unwrap();
    assert!(!invalidated.complete);
    assert_eq!(
        invalidated.pending_dirty_rows, 1,
        "a real filesystem mismatch must durably dirty the affected row so a later pass can converge"
    );

    let refreshed = broker
        .refresh_cleanup_cohort_aliases(None)
        .unwrap()
        .unwrap();
    assert!(refreshed.complete);
    assert_eq!(refreshed.generation, initial.generation);
    let refreshed_alias = broker
        .store()
        .cleanup_cohort_indexed_rows_page(
            crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
            unrelated_id - 1,
            1,
        )
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(refreshed_alias.session_id, unrelated_id);
    assert_eq!(
        refreshed_alias.canonical_path,
        candidate_path.to_string_lossy()
    );
    let current_cohort = broker
        .closed_artifact_checkout_cohort_for_session(session.id, &candidate_path, None)
        .unwrap()
        .unwrap();
    let mut current_ids = current_cohort.session_ids();
    current_ids.sort_unstable();
    assert_eq!(current_ids, vec![session.id, unrelated_id]);
}
