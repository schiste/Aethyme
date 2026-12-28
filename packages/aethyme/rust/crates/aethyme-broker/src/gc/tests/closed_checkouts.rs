//! Sweeping the build caches of closed checkouts.

use super::*;

#[test]
fn artifact_sweep_preserves_shared_consumers_with_or_without_a_bound_worktree_root() {
    for bound in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(&root, &["add", "README.md"]);
        git(&root, &["commit", "-qm", "fixture"]);
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        if bound {
            broker
                .start_worktree("bind only this repository", None)
                .unwrap();
        }
        let cache_root = broker
            .storage_context()
            .preparation_cache_root()
            .unwrap()
            .unwrap();
        let other_repository = "b".repeat(64);
        let protected = cache_root.join(&other_repository).join("bbbbbbbbbbbb");
        std::fs::create_dir_all(&protected).unwrap();
        std::fs::write(protected.join("payload"), b"live in another repository").unwrap();
        let repository = "a".repeat(64);
        let store = cache_root.join(&repository);
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(store.join("old-cache"), b"witnessed rotation").unwrap();
        let resource_db_path = broker
            .storage_context()
            .host_resource_db_path
            .clone()
            .unwrap();
        let identity =
            crate::preparation::rotation_debt::DirectoryIdentity::capture(&cache_root).unwrap();
        let debt = crate::preparation::rotation_debt::RotationDebt::new(
            &repository,
            &crate::preparation::rotation_debt::new_transaction_id(),
            identity.clone(),
            crate::preparation::rotation_debt::DirectoryIdentity::capture(&store).unwrap(),
        )
        .unwrap();
        crate::preparation::rotation_journal::publish(
            &resource_db_path,
            &cache_root,
            &identity.encode().unwrap(),
            &repository,
            &crate::preparation::rotation_debt::encode(&debt).unwrap(),
        )
        .unwrap();
        let policy = RetentionPolicy {
            artifact_sweep_budget_ms: 5000,
            ..RetentionPolicy::default()
        };
        let (outcome, entries) = broker
            .sweep_artifacts_autonomously_with_deadlines(
                &policy,
                ArtifactSweepScope::Drain,
                None,
                None,
                None,
                ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
            )
            .unwrap();
        assert!(
            !outcome.complete,
            "consumer coverage remains unproven even when bound={bound}"
        );
        assert!(
            entries > 0,
            "independent witnessed recovery must progress when bound={bound}"
        );
        assert!(!store.join("old-cache").exists());
        assert_eq!(
            std::fs::read(protected.join("payload")).unwrap(),
            b"live in another repository"
        );
    }
}

#[test]
fn closed_artifact_sweep_defers_while_managed_producer_is_admitted() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, cache) = closed_artifact_cache(&mut broker, "producer busy");
    enable_closed_artifact_sweep(&root);
    let mut producer =
        managed_test_artifact_producer(&root, &worktree, session_id, "gc-test:producer-busy");

    let (complete_while_admitted, removed_while_admitted) =
        run_closed_artifact_sweep(&mut broker, &root, session_id);
    assert!(
        !complete_while_admitted,
        "a contended producer key is incomplete"
    );
    assert_eq!(removed_while_admitted, 0);
    assert!(
        cache.is_dir(),
        "the managed producer's cache remains intact"
    );
    assert!(
        decode_interrupted_paths(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                .unwrap()
                .as_deref()
        )
        .unwrap()
        .is_empty(),
        "admission must be acquired before publishing a new removal intent"
    );

    producer.finish_not_started().unwrap();
    drop(producer);
    let (complete_after_settlement, removed_after_settlement) =
        run_closed_artifact_sweep(&mut broker, &root, session_id);
    assert!(complete_after_settlement);
    assert_eq!(removed_after_settlement, 1);
    assert!(!cache.exists());
}

#[test]
fn build_output_deferred_by_a_held_gc_lock_is_reclaimed_by_the_next_lap() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, cache) = closed_artifact_cache(&mut broker, "deferred by lock");
    // A day of closed-worktree grace, the default; build output has none
    // (`artifact_reclaim_days = 0`), so it must not wait for the grace.
    set_closed_worktree_grace(&root, 24);
    assert!(!broker.artifact_sweep_recovery_requested().unwrap());

    // The detached worker holds the GC lock while finish closes a session.
    let held = GcLock::acquire(&root).unwrap();
    let deferred = broker.reclaim_closed_session_artifacts(session_id).unwrap();
    assert!(!deferred.complete, "a skipped reclaim is not complete");
    assert_eq!(deferred.directories_reclaimed, 0);
    assert!(cache.is_dir());
    assert!(
        broker.artifact_sweep_recovery_requested().unwrap(),
        "the deferred reclaim leaves a durable request for another lap"
    );
    assert!(
        !test_worker_retry_pending(&mut broker, now_ms()).unwrap(),
        "the next open may admit a worker for it at once"
    );
    drop(held);

    let generation = broker
        .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
        .unwrap()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap();
    let policy = load_retention_policy(&root).unwrap();
    broker
        .run_artifact_sweep_recovery_worker_loop(
            &policy,
            generation,
            Some(1),
            None,
            |broker, policy, _remaining| {
                broker.sweep_artifacts_autonomously_with_test_deadlines(
                    policy,
                    ArtifactSweepScope::AutomaticContinuation,
                    Instant::now() + Duration::from_secs(30),
                    Instant::now() + Duration::from_secs(30),
                )
            },
        )
        .unwrap();
    assert!(
        !cache.exists(),
        "the next lap reclaims the closed session's build output"
    );
    assert!(
        worktree.join("README.md").is_file(),
        "the checkout itself still waits for its closed-worktree grace"
    );
    assert!(GitRepo::discover(&worktree).is_ok());
}

#[test]
fn closed_artifact_sweep_retains_a_dropped_unknown_producer_marker() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, cache) = closed_artifact_cache(&mut broker, "unknown producer");
    enable_closed_artifact_sweep(&root);
    let producer =
        managed_test_artifact_producer(&root, &worktree, session_id, "gc-test:unknown-producer");
    // Simulate broker death: Drop releases the advisory lock but deliberately
    // leaves the durable pre-dispatch marker unknown to future sweepers.
    drop(producer);

    let (complete, removed) = run_closed_artifact_sweep(&mut broker, &root, session_id);
    assert!(
        !complete,
        "an unknown producer marker keeps the pass incomplete"
    );
    assert_eq!(removed, 0);
    assert!(cache.is_dir());
    let blocked = broker
        .artifact_sweep_meta_get(ARTIFACT_SWEEP_BLOCKED_PATHS_KEY)
        .unwrap()
        .expect("the unknown marker is recorded as a bounded blocker");
    assert!(blocked.contains("artifact_use_unknown_producer"));
    assert!(
        decode_interrupted_paths(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                .unwrap()
                .as_deref()
        )
        .unwrap()
        .is_empty(),
        "an unknown marker must not publish a false removal intent"
    );
}

#[test]
fn closed_artifact_sweep_advances_to_an_unrelated_checkout_when_one_key_is_busy() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (busy_id, busy_worktree, busy_cache) =
        closed_artifact_cache(&mut broker, "busy closed checkout");
    let (free_id, _free_worktree, free_cache) =
        closed_artifact_cache(&mut broker, "free closed checkout");
    enable_closed_artifact_sweep(&root);
    let mut producer = managed_test_artifact_producer(
        &root,
        &busy_worktree,
        busy_id,
        "gc-test:unrelated-checkout",
    );

    let policy = load_retention_policy(&root).unwrap();
    let (outcome, _) = broker
        .sweep_artifacts_autonomously_with_deadlines(
            &policy,
            ArtifactSweepScope::Drain,
            None,
            None,
            None,
            ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
        )
        .unwrap();
    assert!(!outcome.complete, "the busy checkout remains a blocker");
    assert!(busy_cache.is_dir());
    assert!(
        !free_cache.exists(),
        "the unrelated checkout still progresses"
    );

    producer.finish_not_started().unwrap();
    drop(producer);
    assert_eq!(
        broker.store().session(free_id).unwrap().status,
        crate::SessionStatus::Closed
    );
}

#[test]
fn a_sweep_skips_a_cleaned_row_whose_folder_is_still_there() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (cleaned_id, _worktree, kept_cache) =
        closed_artifact_cache(&mut broker, "cleaned row, reused folder");
    let (_closed_id, _worktree, free_cache) =
        closed_artifact_cache(&mut broker, "retained closed row");
    enable_closed_artifact_sweep(&root);
    rusqlite::Connection::open(root.join(".aethyme/broker.db"))
        .unwrap()
        .execute(
            "UPDATE sessions SET status = 'cleaned', cleanup_state = 'cleaned' WHERE id = ?1",
            [cleaned_id],
        )
        .unwrap();

    let policy = load_retention_policy(&root).unwrap();
    let sweep = |broker: &mut Broker| {
        broker
            .sweep_artifacts_autonomously_with_deadlines(
                &policy,
                ArtifactSweepScope::Drain,
                None,
                None,
                None,
                ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
            )
            .unwrap()
            .0
    };
    let outcome = sweep(&mut broker);
    assert!(outcome.complete, "a skipped row leaves nothing to retry");
    assert_eq!(outcome.blockers.total, 0);
    assert!(kept_cache.is_dir(), "no removal acts for a cleaned row");
    assert!(!free_cache.exists(), "the retained row is still swept");

    // An interrupted removal under the folder is judged as before, and
    // its refusal is not one that trying again soon helps.
    let key = kept_cache.canonicalize().unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, &key.to_string_lossy())
        .unwrap();
    let outcome = sweep(&mut broker);
    assert!(!outcome.complete);
    assert_eq!(
        outcome.blockers.by_reason.keys().collect::<Vec<_>>(),
        ["closed_checkout_not_retained"]
    );
    assert!(kept_cache.is_dir());
    assert!(!ARTIFACT_SWEEP_POSTPONED_REASONS.contains(&"closed_checkout_not_retained"));
}

#[test]
fn closed_artifact_sweep_rechecks_admission_before_resuming_interrupted_removal() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, cache) = closed_artifact_cache(&mut broker, "interrupted cache");
    enable_closed_artifact_sweep(&root);
    let cache_key = cache.canonicalize().unwrap().to_string_lossy().into_owned();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, &cache_key)
        .unwrap();
    let mut producer =
        managed_test_artifact_producer(&root, &worktree, session_id, "gc-test:interrupted-resume");

    let (complete_while_admitted, removed_while_admitted) =
        run_closed_artifact_sweep(&mut broker, &root, session_id);
    assert!(!complete_while_admitted);
    assert_eq!(removed_while_admitted, 0);
    assert!(cache.is_dir());
    assert_eq!(
        decode_interrupted_paths(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                .unwrap()
                .as_deref()
        )
        .unwrap(),
        vec![cache_key.clone()],
        "a busy resumed path keeps its durable removal intent"
    );

    producer.finish_not_started().unwrap();
    drop(producer);
    let (complete_after_settlement, removed_after_settlement) =
        run_closed_artifact_sweep(&mut broker, &root, session_id);
    assert!(complete_after_settlement);
    assert_eq!(removed_after_settlement, 1);
    assert!(!cache.exists());
    assert!(
        decode_interrupted_paths(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                .unwrap()
                .as_deref()
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn closed_artifact_sweep_completes_missing_paths_but_retains_replaced_checkouts() {
    let (temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (missing_id, _missing_worktree, missing_cache) =
        closed_artifact_cache(&mut broker, "missing cache candidate");
    let (replaced_id, replaced_worktree, replaced_cache) =
        closed_artifact_cache(&mut broker, "replaced checkout");
    enable_closed_artifact_sweep(&root);

    let missing_key = missing_cache
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let replaced_key = replaced_cache
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let queued = encode_interrupted_paths(&[missing_key.clone(), replaced_key.clone()]).unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, &queued)
        .unwrap();
    std::fs::remove_dir_all(&missing_cache).unwrap();

    let moved_checkout = temporary.path().join("moved-replaced-checkout");
    std::fs::rename(&replaced_worktree, &moved_checkout).unwrap();
    let replacement = temporary.path().join("replacement-checkout");
    let replacement_cache = replacement.join("target");
    std::fs::create_dir_all(&replacement_cache).unwrap();
    std::fs::write(replacement_cache.join("payload"), b"preserve replacement").unwrap();
    std::os::unix::fs::symlink(&replacement, &replaced_worktree).unwrap();

    let policy = load_retention_policy(&root).unwrap();
    let (outcome, _) = broker
        .sweep_artifacts_autonomously_with_deadlines(
            &policy,
            ArtifactSweepScope::Drain,
            None,
            None,
            None,
            ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
        )
        .unwrap();
    assert!(
        !outcome.complete,
        "a present replacement root remains blocked"
    );
    assert_eq!(
        broker.store().session(missing_id).unwrap().status,
        crate::SessionStatus::Closed
    );
    assert_eq!(
        broker.store().session(replaced_id).unwrap().status,
        crate::SessionStatus::Closed
    );
    assert!(replaced_worktree.is_symlink());
    assert_eq!(
        std::fs::read(replacement_cache.join("payload")).unwrap(),
        b"preserve replacement"
    );
    assert_eq!(
        decode_interrupted_paths(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                .unwrap()
                .as_deref()
        )
        .unwrap(),
        vec![replaced_key],
        "only the proven-absent candidate may be retired from the queue"
    );
    let blocked = broker
        .artifact_sweep_meta_get(ARTIFACT_SWEEP_BLOCKED_PATHS_KEY)
        .unwrap()
        .expect("the replacement root is recorded as blocked");
    assert!(blocked.contains("worktree_root_replaced"));
}
