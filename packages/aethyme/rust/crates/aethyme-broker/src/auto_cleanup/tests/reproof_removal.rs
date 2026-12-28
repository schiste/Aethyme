//! Removal and reclaim under an ownership re-proof.

use super::*;

#[test]
fn checkout_removal_reproves_a_schema_two_witness_after_a_device_renumber() {
    let (_owner, _storage, mut broker, session) = retirement_fixture();
    broker
        .close_abandoning_unpushed(session.id, "device renumber fixture")
        .unwrap();
    let path = PathBuf::from(&session.worktree_path);
    let mut saved = broker
        .store()
        .spawned_worktree_instance_witness(session.id)
        .unwrap()
        .expect("spawn captures a witness");
    // What a pre-UUID spawn saved, seen after a restart renumbered every
    // mount: same objects and generation, new device numbers.
    saved.schema_version = 2;
    saved.volume_uuids = None;
    saved.worktree_device += 1000;
    saved.git_pointer_device += 1000;
    saved.git_admin_device += 1000;
    saved.git_common_device += 1000;
    rewrite_spawn_witness(&mut broker, session.id, &saved);

    let reclaim = broker
        .closed_artifact_checkout_cohort_for_session(session.id, &path, None)
        .unwrap()
        .expect("GC reclaim shares the automatic lane's re-proof");
    assert_eq!(
        reclaim.ownership_reproof(),
        Some(OWNERSHIP_REPROOF_DEVICE_RENUMBER)
    );
    assert!(
        reclaim.matches_checkout_instance(&GitRepo::discover(&path).unwrap()),
        "the final unlink guard accepts the re-proven instance"
    );
    let cohort = match broker
        .closed_checkout_cohort_for_removal(session.id, &path, None)
        .unwrap()
    {
        ClosedArtifactCheckoutCohortResolution::Available(cohort) => cohort,
        other => panic!("the renumbered checkout must be re-proven: {other:?}"),
    };
    assert_eq!(
        cohort.ownership_reproof(),
        Some(OWNERSHIP_REPROOF_DEVICE_RENUMBER)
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
        _ => panic!("the renumbered checkout must remain a cleanup candidate"),
    };
    let head = GitRepo::discover(&path).unwrap().head_commit().unwrap();
    let upstream = ("main".into(), head.clone());
    let selected = ContainmentProof {
        head: head.clone(),
        containing_commit: head,
        proof: "fixture unchanged HEAD".into(),
        interrupted_removal_deletions: 0,
        ownership_reproof: None,
    };
    let verdict_for = |broker: &mut crate::Broker| {
        let mut lease_process_table = LeaseProcessTableSnapshot::default();
        broker.auto_cleanup_verdict(
            &candidate,
            &AutoCleanupPolicy::default(),
            &upstream,
            AutoCleanupVerdictOptions {
                deep: false,
                deadline: None,
                selected: Some(&selected),
                lease_process_table: &mut lease_process_table,
                gate_witnesses: &mut GateWitnessSnapshot::default(),
                live_index: None,
            },
        )
    };
    let proof = verdict_for(&mut broker).expect("the re-proof authorizes the verdict");
    assert_eq!(
        proof.ownership_reproof,
        Some(OWNERSHIP_REPROOF_DEVICE_RENUMBER),
        "the verdict records the re-proof it used"
    );

    // A detached HEAD fails the branch condition: kept, and countable.
    git(&path, &["checkout", "-q", "--detach"]);
    match verdict_for(&mut broker) {
        Err(NotRemoved::Keep(reason)) => {
            assert_eq!(
                kept_reason_code(&reason),
                "ownership_reproof_refused",
                "{reason}"
            );
            assert!(
                reason.contains("the checkout is not on the session branch"),
                "{reason}"
            );
        }
        other => panic!("a detached checkout must be kept: {other:?}"),
    }
}

#[test]
fn checkout_removal_refuses_a_renumbered_witness_whose_root_was_replaced() {
    let (_owner, _storage, mut broker, session) = retirement_fixture();
    broker
        .close_abandoning_unpushed(session.id, "replaced root fixture")
        .unwrap();
    let path = PathBuf::from(&session.worktree_path);
    let mut saved = broker
        .store()
        .spawned_worktree_instance_witness(session.id)
        .unwrap()
        .expect("spawn captures a witness");
    saved.schema_version = 2;
    saved.volume_uuids = None;
    saved.worktree_device += 1000;
    saved.git_pointer_device += 1000;
    saved.git_admin_device += 1000;
    saved.git_common_device += 1000;
    // Another root generation: not the directory the broker spawned.
    saved.root_generation_sha256 = Some("d".repeat(64));
    rewrite_spawn_witness(&mut broker, session.id, &saved);
    assert!(matches!(
        broker
            .closed_checkout_cohort_for_removal(session.id, &path, None)
            .unwrap(),
        ClosedArtifactCheckoutCohortResolution::Unavailable(
            ClosedArtifactCheckoutCohortUnavailableReason::SpawnedWitnessMismatch
        )
    ));
}

/// GC reclaim and compaction share the automatic lane's re-proof, and
/// keep each refusal apart: the Git half (a detached checkout) and the
/// filesystem half (another inode) have their own cohort codes.
#[test]
fn gc_reclaim_reproves_a_renumbered_witness_and_reports_each_refusal() {
    use crate::auto_cleanup::{
        ClosedArtifactCheckoutCohortResolution as Resolution,
        ClosedArtifactCheckoutCohortUnavailableReason as Reason,
    };

    let (_owner, _storage, mut broker, session) = retirement_fixture();
    broker
        .close_abandoning_unpushed(session.id, "gc reclaim renumber fixture")
        .unwrap();
    let path = PathBuf::from(&session.worktree_path);
    let mut saved = broker
        .store()
        .spawned_worktree_instance_witness(session.id)
        .unwrap()
        .expect("spawn captures a witness");
    saved.schema_version = 2;
    saved.volume_uuids = None;
    saved.worktree_device += 1000;
    saved.git_pointer_device += 1000;
    saved.git_admin_device += 1000;
    saved.git_common_device += 1000;
    rewrite_spawn_witness(&mut broker, session.id, &saved);
    let reclaim = |broker: &mut crate::Broker| {
        broker
            .closed_artifact_checkout_cohort_for_session_detailed(session.id, &path, None)
            .unwrap()
    };
    match reclaim(&mut broker) {
        Resolution::Available(cohort) => assert_eq!(
            cohort.ownership_reproof(),
            Some(OWNERSHIP_REPROOF_DEVICE_RENUMBER)
        ),
        other => panic!("GC reclaim must re-prove the renumbered checkout: {other:?}"),
    }

    git(&path, &["checkout", "-q", "--detach"]);
    assert_eq!(
        match reclaim(&mut broker) {
            Resolution::Unavailable(reason) => reason,
            Resolution::Available(_) => panic!("a detached checkout must not be re-proven"),
        },
        Reason::OwnershipReproofRefused
    );
    git(&path, &["checkout", "-q", session.branch.as_str()]);

    saved.worktree_inode ^= 1 << 40;
    rewrite_spawn_witness(&mut broker, session.id, &saved);
    assert_eq!(
        match reclaim(&mut broker) {
            Resolution::Unavailable(reason) => reason,
            Resolution::Available(_) => panic!("another inode must not be re-proven"),
        },
        Reason::SpawnedWitnessMismatch
    );
}

/// The retirement rechecks a compaction runs build the GC cohort again,
/// so they must build the same cohort, but their re-proof decisions are
/// counted in their own lane, never under `gc_*`.
#[test]
fn retirement_rechecks_count_their_reproof_apart_from_gc() {
    let (_owner, _storage, mut broker, session) = retirement_fixture();
    broker
        .close_abandoning_unpushed(session.id, "retirement reproof lane fixture")
        .unwrap();
    let path = PathBuf::from(&session.worktree_path);
    let mut saved = broker
        .store()
        .spawned_worktree_instance_witness(session.id)
        .unwrap()
        .expect("spawn captures a witness");
    saved.schema_version = 2;
    saved.volume_uuids = None;
    saved.worktree_device += 1000;
    saved.git_pointer_device += 1000;
    saved.git_admin_device += 1000;
    saved.git_common_device += 1000;
    rewrite_spawn_witness(&mut broker, session.id, &saved);

    let counts = |broker: &mut crate::Broker, retirement: bool| {
        let recorder = crate::phase_telemetry::Recorder::default();
        let cohort = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            let cohort = if retirement {
                broker.closed_artifact_checkout_cohort_for_retirement(session.id, &path, None)
            } else {
                broker.closed_artifact_checkout_cohort_for_session(session.id, &path, None)
            };
            cohort
                .unwrap()
                .expect("the renumbered checkout is re-proven")
        };
        (cohort, recorder.totals().1)
    };
    let (gc_cohort, gc_counts) = counts(&mut broker, false);
    let (retirement_cohort, retirement_counts) = counts(&mut broker, true);
    assert_eq!(
        retirement_cohort, gc_cohort,
        "a retirement recheck must compare equal to the cohort GC chose"
    );
    assert_eq!(
        retirement_cohort.ownership_reproof(),
        Some(OWNERSHIP_REPROOF_DEVICE_RENUMBER)
    );
    assert_eq!(
        gc_counts.get("gc_ownership_reproved"),
        Some(&1),
        "{gc_counts:?}"
    );
    assert_eq!(
        retirement_counts.get("retirement_ownership_reproved"),
        Some(&1),
        "{retirement_counts:?}"
    );
    assert!(
        !retirement_counts
            .keys()
            .any(|name| name.starts_with("gc_ownership")),
        "{retirement_counts:?}"
    );

    git(&path, &["checkout", "-q", "--detach"]);
    let recorder = crate::phase_telemetry::Recorder::default();
    {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        assert!(
            broker
                .closed_artifact_checkout_cohort_for_retirement(session.id, &path, None)
                .unwrap()
                .is_none(),
            "a detached checkout must not be re-proven"
        );
    }
    let (_, refused) = recorder.totals();
    assert_eq!(
        refused.get("retirement_ownership_reproof_refused"),
        Some(&1),
        "{refused:?}"
    );
    assert!(
        !refused.keys().any(|name| name.starts_with("gc_ownership")),
        "{refused:?}"
    );
}

/// The verdict re-makes the re-proof against a fresh observation after
/// building the cohort: a registration broken in between keeps the
/// checkout even though the cohort accepted it.
#[test]
fn the_verdict_recheck_refuses_a_checkout_changed_after_the_cohort() {
    let mut fixture = RenumberFixture::new();
    let session_id = fixture.session.id;
    let saved = fixture.saved.clone();
    rewrite_spawn_witness(&mut fixture.broker, session_id, &saved);
    std::fs::write(
        fixture.broker.main_root().join(".aethyme/broker.toml"),
        "[retention]\nclosed_worktree_grace_hours = 0\n",
    )
    .unwrap();
    let closed = fixture.broker.store().session(session_id).unwrap();
    let group = AutoCleanupCheckoutGroup {
        worktree: fixture.path.clone(),
        sessions: vec![closed],
        complete: true,
        cursor_session_id: session_id,
    };
    let candidate = match fixture
        .broker
        .auto_cleanup_candidate_for_group(&group, &[], &[], None)
        .unwrap()
    {
        AutoCleanupGroupInspection::Candidate(candidate) => candidate,
        _ => panic!("the renumbered checkout must be a cleanup candidate"),
    };
    let head = GitRepo::discover(&fixture.path)
        .unwrap()
        .head_commit()
        .unwrap();
    let upstream = ("main".into(), head.clone());
    let selected = ContainmentProof {
        head: head.clone(),
        containing_commit: head,
        proof: "fixture unchanged HEAD".into(),
        interrupted_removal_deletions: 0,
        ownership_reproof: None,
    };
    let gitdir = Path::new(&fixture.current.git_admin_path).join("gitdir");
    let original = std::fs::read(&gitdir).unwrap();
    let broken = gitdir.clone();
    AFTER_REMOVAL_COHORT_HOOK.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |_: &Path| {
            std::fs::write(&broken, "/nonexistent/checkout/.git\n").unwrap();
        }));
    });
    let mut lease_process_table = LeaseProcessTableSnapshot::default();
    let verdict = fixture.broker.auto_cleanup_verdict(
        &candidate,
        &AutoCleanupPolicy::default(),
        &upstream,
        AutoCleanupVerdictOptions {
            deep: false,
            deadline: None,
            selected: Some(&selected),
            lease_process_table: &mut lease_process_table,
            gate_witnesses: &mut GateWitnessSnapshot::default(),
            live_index: None,
        },
    );
    AFTER_REMOVAL_COHORT_HOOK.with(|hook| *hook.borrow_mut() = None);
    std::fs::write(&gitdir, &original).unwrap();
    match verdict {
        Err(NotRemoved::Keep(reason)) => assert!(
            reason.contains("worktree instance no longer matches its spawn record"),
            "{reason}"
        ),
        other => panic!("the fresh re-check must keep it: {other:?}"),
    }
}

/// A closed checkout whose directory is gone is judged by one stat,
/// under its own code, before any Git process.
#[test]
fn a_missing_checkout_directory_is_kept_as_checkout_missing() {
    let (_owner, _storage, mut broker, session) = retirement_fixture();
    broker
        .close_abandoning_unpushed(session.id, "missing directory fixture")
        .unwrap();
    let closed = broker.store().session(session.id).unwrap();
    let gone = broker.main_root().parent().unwrap().join("gone-checkout");
    let group = AutoCleanupCheckoutGroup {
        worktree: gone,
        sessions: vec![closed],
        complete: true,
        cursor_session_id: session.id,
    };
    match broker
        .auto_cleanup_candidate_for_group(&group, &[], &[], None)
        .unwrap()
    {
        AutoCleanupGroupInspection::Kept(kept) => {
            assert_eq!(
                kept_reason_code(&kept.reason),
                "checkout_missing",
                "{}",
                kept.reason
            );
        }
        _ => panic!("a missing directory must be kept"),
    }
}
