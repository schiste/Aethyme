//! The outbox of checkouts a finish retained.

use super::*;

#[cfg(unix)]
#[test]
fn retained_checkout_outbox_reconciliation_preserves_cooldown() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();
    let stale = broker
        .start_worktree("stale open retirement candidate", None)
        .unwrap();
    age_open_session_for_retirement(&mut broker, stale.id, Path::new(&stale.worktree_path));
    let connection = rusqlite::Connection::open(broker.store().db_path()).unwrap();
    let future_checkout_cleanup = now_ms().saturating_add(24 * 60 * 60 * 1_000);
    connection
        .execute(
            "INSERT INTO sessions (worktree_path, branch, origin, status, cleanup_state,
                 created_at, updated_at, last_activity_at, closed_at)
             VALUES (?1, 'agent/retained', 'spawned', 'cleaned', 'closed', 1, 1, 1, 1)",
            [root.join("retained-checkout").to_string_lossy().as_ref()],
        )
        .unwrap();
    let session_id = connection.last_insert_rowid();
    connection
        .execute(
            "INSERT INTO closed_checkout_cleanup_requests
                 (session_id, requested_at_ms, not_before_ms, last_progress_at_ms)
             VALUES (?1, 1, 1, 1)",
            [session_id],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE closed_checkout_cleanup_requests SET not_before_ms = ?1
                 WHERE session_id = ?2",
            rusqlite::params![future_checkout_cleanup, session_id],
        )
        .unwrap();
    drop(connection);
    broker
        .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY, "7")
        .unwrap();
    broker
        .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY, "7")
        .unwrap();
    let retry_after = future_checkout_cleanup.to_string();
    broker
        .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY, &retry_after)
        .unwrap();
    broker.reconcile_checkout_cleanup_outbox().unwrap();
    broker.reconcile_checkout_cleanup_outbox().unwrap();
    assert_eq!(
        broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY)
            .unwrap()
            .as_deref(),
        Some(retry_after.as_str())
    );
    assert!(
        broker
            .auto_checkout_cleanup_retry_pending(now_ms())
            .unwrap()
    );
    assert!(
        broker
            .store()
            .pending_checkout_cleanup_request(session_id)
            .unwrap()
            .unwrap()
            .completed_at_ms
            .is_none(),
        "retained checkout must remain an outstanding obligation"
    );

    let policy = load_retention_policy(root).unwrap();
    let retirement_generation = broker
        .request_session_retirement_if_due(&policy, ArtifactSweepScope::Inline)
        .unwrap()
        .expect("session retirement has an independent request");
    assert!(
        broker
            .auto_checkout_cleanup_retry_pending(now_ms())
            .unwrap(),
        "the physical checkout lane remains in cooldown"
    );
    assert!(
        broker
            .session_retirement_due_generation(now_ms())
            .unwrap()
            .is_some(),
        "retirement admission does not inherit checkout cooldown"
    );
    broker
        .run_session_retirement_recovery_worker_loop(
            retirement_generation,
            Some(SESSION_RETIREMENT_WORKER_MAX_PASSES),
            Some(Duration::from_secs(5)),
        )
        .unwrap();
    assert_eq!(
        broker.store().session(stale.id).unwrap().cleanup_state,
        crate::SessionCleanupState::Closed,
        "the stale open session retires despite a future closed-checkout cleanup"
    );
    assert!(
        broker
            .store()
            .pending_checkout_cleanup_request(session_id)
            .unwrap()
            .unwrap()
            .completed_at_ms
            .is_none(),
        "retirement does not consume the closed checkout's physical-removal request"
    );
    assert!(
        broker
            .auto_checkout_cleanup_retry_pending(now_ms())
            .unwrap(),
        "retirement leaves the physical-removal cooldown intact"
    );
}

/// Worker admission is the largest share of a writable open's recovery
/// work, so its first step is named on the metric line too.
#[test]
fn worker_admission_records_its_cleanup_outbox_step() {
    let (_temporary, root, storage, _journal_path) = repository_with_pending_gc_journal();
    let recorder = crate::phase_telemetry::Recorder::default();
    {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let _broker = storage.open(&root).expect("normal writable open");
    }
    let (_, counts) = recorder.totals();
    assert_eq!(
        counts.get("open_gc_worker_admission"),
        Some(&1),
        "{counts:?}"
    );
    assert_eq!(
        counts.get("worker_admission_cleanup_outbox"),
        Some(&1),
        "{counts:?}"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn broker_open_keeps_published_rotation_debt_pending_when_sweep_is_disabled() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(&root, &["add", "README.md"]);
    git(&root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nartifact_sweep_budget_ms = 0\n",
    )
    .unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    // Startup maintenance is deferred until this repository has an
    // identity-bound worktree root. Create the binding through the real
    // managed lifecycle before publishing the debt that the reopen must
    // recover.
    let _binding_session = broker
        .start_worktree("rotation debt fixture", None)
        .unwrap();
    let cache_root = broker
        .storage_context()
        .preparation_cache_root()
        .expect("test storage has a captured preparation-cache root")
        .expect("captured cache root exists");
    std::fs::create_dir_all(&cache_root).unwrap();
    let repository = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let store = cache_root.join(repository);
    std::fs::create_dir(&store).unwrap();
    std::fs::write(store.join("payload"), b"preserve until verified recovery").unwrap();
    let root_identity =
        crate::preparation::rotation_debt::DirectoryIdentity::capture(&cache_root).unwrap();
    let debt = crate::preparation::rotation_debt::RotationDebt::new(
        repository,
        &crate::preparation::rotation_debt::new_transaction_id(),
        root_identity.clone(),
        crate::preparation::rotation_debt::DirectoryIdentity::capture(&store).unwrap(),
    )
    .unwrap();
    let resource_db_path = broker
        .storage_context()
        .host_resource_db_path
        .clone()
        .expect("the fixture captures its host-resource database");
    let payload = crate::preparation::rotation_debt::encode(&debt).unwrap();
    crate::preparation::rotation_journal::publish(
        &resource_db_path,
        &cache_root,
        &root_identity.encode().unwrap(),
        repository,
        &payload,
    )
    .unwrap();
    crate::preparation::rotation_debt::publish(&cache_root, debt).unwrap();
    let retained = crate::preparation::rotation_debt::read(&cache_root, repository)
        .unwrap()
        .expect("the witness is published before the cache is retired");
    crate::preparation::rotation_debt::retire_original_store(&cache_root, &retained).unwrap();
    let retired = cache_root.join(format!("{repository}.retired"));
    drop(broker);

    // This is a normal startup path. No explicit maintenance call repairs
    // the state: Broker::open must notice the published witness itself.
    let mut reopened = storage.open(&root).unwrap();
    let requested = reopened
        .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
        .unwrap()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0);
    let completed = reopened
        .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
        .unwrap()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0);
    assert!(
        requested > completed,
        "the recovered request remains pending"
    );
    assert!(
        crate::preparation::rotation_debt::read(&cache_root, repository)
            .unwrap()
            .is_some(),
        "zero-budget startup must retain the durable debt witness"
    );
    assert_eq!(
        std::fs::read(retired.join("payload")).unwrap(),
        b"preserve until verified recovery",
        "zero-budget startup must not delete the old cache store"
    );
}
