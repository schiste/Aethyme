//! The state a sweep stores, per repository and scope.

use super::*;

#[test]
fn artifact_sweep_state_is_shared_by_linked_worktrees_but_isolated_by_storage_context() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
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
    let linked = temporary.path().join("linked-worktree");
    git(
        &root,
        &[
            "worktree",
            "add",
            "--detach",
            linked.to_str().unwrap(),
            "HEAD",
        ],
    );

    let storage_a = crate::test_storage::TestStorage::new();
    let mut root_broker = storage_a.open(&root).unwrap();
    let root_namespace = root_broker.ensure_artifact_sweep_namespace().unwrap();
    let interrupted_a = root.join("target").to_string_lossy().into_owned();
    root_broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, "41")
        .unwrap();
    root_broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "9")
        .unwrap();
    root_broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "4")
        .unwrap();
    root_broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, &interrupted_a)
        .unwrap();
    let captured_cache_root = root_broker
        .storage_context()
        .preparation_cache_root()
        .unwrap()
        .unwrap();
    assert!(
        root_broker
            .artifact_sweep_budget_roots(ArtifactSweepScope::AutomaticContinuation)
            .contains(&captured_cache_root)
    );
    drop(root_broker);

    let mut linked_broker = storage_a.open(&linked).unwrap();
    let expected_main_root = root.canonicalize().unwrap();
    assert_eq!(linked_broker.main_root(), expected_main_root.as_path());
    assert_eq!(
        linked_broker.ensure_artifact_sweep_namespace().unwrap(),
        root_namespace,
        "a linked checkout in the same repository and storage context reuses its namespace"
    );
    assert_eq!(
        linked_broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)
            .unwrap()
            .as_deref(),
        Some("41")
    );
    assert_eq!(
        linked_broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
            .unwrap()
            .as_deref(),
        Some("9")
    );
    assert_eq!(
        linked_broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
            .unwrap()
            .as_deref(),
        Some("4")
    );
    assert_eq!(
        linked_broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
            .unwrap()
            .as_deref(),
        Some(interrupted_a.as_str())
    );
    let registered: Vec<String> = serde_json::from_str(
        &linked_broker
            .store()
            .meta_get("gc.artifact_sweep.v2.context_registry")
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        registered,
        vec![root_namespace.clone()],
        "linked-worktree opens do not consume additional namespace slots"
    );
    drop(linked_broker);

    let storage_b = crate::test_storage::TestStorage::new();
    let mut broker_b = storage_b.open(&root).unwrap();
    let namespace_b = broker_b.ensure_artifact_sweep_namespace().unwrap();
    assert_ne!(root_namespace, namespace_b);
    broker_b
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, "7")
        .unwrap();
    broker_b
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "12")
        .unwrap();
    broker_b
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "12")
        .unwrap();
    broker_b
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, "")
        .unwrap();
    assert_eq!(
        broker_b
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)
            .unwrap()
            .as_deref(),
        Some("7")
    );
    assert_eq!(
        broker_b
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
            .unwrap()
            .as_deref(),
        Some("12")
    );
    assert_eq!(
        broker_b
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
            .unwrap()
            .as_deref(),
        Some("12")
    );
    assert_eq!(
        broker_b
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
            .unwrap()
            .as_deref(),
        Some("")
    );
    drop(broker_b);

    let mut reopened_a = storage_a.open(&root).unwrap();
    assert_eq!(
        reopened_a.ensure_artifact_sweep_namespace().unwrap(),
        root_namespace
    );
    assert_eq!(
        reopened_a
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)
            .unwrap()
            .as_deref(),
        Some("41"),
        "a second effective storage context cannot overwrite the first context's state"
    );
    assert_eq!(
        reopened_a
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
            .unwrap()
            .as_deref(),
        Some("9"),
        "another context cannot overwrite an outstanding recovery generation"
    );
    assert_eq!(
        reopened_a
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
            .unwrap()
            .as_deref(),
        Some("4")
    );
    assert_eq!(
        reopened_a
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
            .unwrap()
            .as_deref(),
        Some(interrupted_a.as_str()),
        "another context cannot clear interrupted-path debt"
    );
}

#[test]
fn legacy_artifact_sweep_state_is_reported_without_rewriting_raw_values() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nartifact_sweep_budget_ms = 0\n",
    )
    .unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();
    let clear_values = [
        (ARTIFACT_SWEEP_STAMP_KEY, "123"),
        (ARTIFACT_SWEEP_CURSOR_KEY, "0"),
        (ARTIFACT_SWEEP_PROGRESS_KEY, "0"),
        (ARTIFACT_SWEEP_INTERRUPTED_KEY, ""),
        (ARTIFACT_SWEEP_BLOCKED_PATHS_KEY, "[]"),
        (ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "5"),
        (ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "5"),
        (ARTIFACT_SWEEP_RETRY_AFTER_KEY, "0"),
        (
            ARTIFACT_SWEEP_WORKER_STATUS_KEY,
            "complete passes=1 entries=0",
        ),
    ];
    for (key, value) in clear_values {
        broker.store().meta_set(key, value).unwrap();
    }

    assert_eq!(
        broker.legacy_artifact_sweep_state(),
        ArtifactSweepLegacyUnscopedState::Clear,
        "a positive old stamp or completed worker status alone is not pending work"
    );
    for (key, value) in clear_values {
        assert_eq!(
            broker.store().meta_get(key).unwrap().as_deref(),
            Some(value)
        );
    }

    let oversized_status = "x".repeat(ARTIFACT_SWEEP_LEGACY_SCALAR_MAX_BYTES + 1);
    broker
        .store()
        .meta_set(ARTIFACT_SWEEP_WORKER_STATUS_KEY, &oversized_status)
        .unwrap();
    assert_eq!(
        broker.legacy_artifact_sweep_state(),
        ArtifactSweepLegacyUnscopedState::UnknownPending,
        "oversized legacy text is not loaded for status inspection"
    );
    assert_eq!(
        broker
            .store()
            .meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
            .unwrap()
            .as_deref(),
        Some(oversized_status.as_str()),
        "oversized legacy text remains unchanged"
    );
    broker
        .store()
        .meta_set(
            ARTIFACT_SWEEP_WORKER_STATUS_KEY,
            "complete passes=1 entries=0",
        )
        .unwrap();

    broker
        .store()
        .meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
        .unwrap();
    assert_eq!(
        broker.legacy_artifact_sweep_state(),
        ArtifactSweepLegacyUnscopedState::UnknownPending,
        "an outstanding legacy request remains visible as unresolved"
    );
    assert_eq!(
        broker
            .store()
            .meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
            .unwrap()
            .as_deref(),
        Some("7")
    );
    broker
        .store()
        .meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "5")
        .unwrap();
    assert_eq!(
        broker.legacy_artifact_sweep_state(),
        ArtifactSweepLegacyUnscopedState::Clear,
        "the BLOB control begins with otherwise clear legacy state"
    );

    let blob = vec![0xff; 16];
    broker
        .store()
        .connection_mut()
        .execute(
            "UPDATE meta SET value = ?2 WHERE key = ?1",
            rusqlite::params![
                ARTIFACT_SWEEP_CURSOR_KEY,
                rusqlite::types::Value::Blob(blob.clone()),
            ],
        )
        .unwrap();
    assert_eq!(
        broker.legacy_artifact_sweep_state(),
        ArtifactSweepLegacyUnscopedState::UnknownPending,
        "unreadable legacy data is retained and reported as unresolved"
    );
    let raw_value: rusqlite::types::Value = broker
        .store()
        .connection()
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            [ARTIFACT_SWEEP_CURSOR_KEY],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(raw_value, rusqlite::types::Value::Blob(blob));
}

#[test]
fn blocker_summary_keeps_exact_reason_counts_before_example_cap() {
    let blocked = (0..40)
        .map(|index| BlockedInterruptedPath {
            path: Some(format!("/worktree/cache-{index}")),
            reason: if index < 23 {
                "removal_unavailable"
            } else {
                "queue_update_unavailable"
            },
        })
        .collect::<Vec<_>>();

    let summary = summarize_artifact_sweep_blockers(&blocked);

    assert_eq!(summary.total, 40);
    assert_eq!(summary.by_reason.get("removal_unavailable"), Some(&23));
    assert_eq!(summary.by_reason.get("queue_update_unavailable"), Some(&17));
    assert_eq!(
        summary.examples.len(),
        ARTIFACT_SWEEP_BLOCKED_DIAGNOSTICS_MAX - 1
    );
    assert_eq!(summary.omitted_examples, 9);
}

#[test]
fn last_artifact_sweep_report_survives_broker_reopen() {
    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(root.path().join("README.md"), "fixture\n").unwrap();
    git(root.path(), &["add", "README.md"]);
    git(root.path(), &["commit", "-qm", "init"]);
    std::fs::create_dir_all(root.path().join(".aethyme")).unwrap();
    std::fs::write(
        root.path().join(".aethyme/broker.toml"),
        "[retention]\nartifact_sweep_budget_ms = 0\n",
    )
    .unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root.path()).unwrap();
    let mut outcome = ArtifactSweepOutcome::no_work(false, None);
    outcome.directories_reclaimed = 2;
    outcome.entries_reclaimed = 7;
    outcome.observed_logical_file_bytes = 4096;
    outcome.preparation_cache_bytes_reclaimed = 512;
    outcome.blockers = ArtifactSweepBlockerSummary {
        total: 1,
        by_reason: BTreeMap::from([("removal_unavailable".into(), 1)]),
        omitted_examples: 0,
        examples: vec![ArtifactSweepBlockerExample {
            path: Some("/worktree/target".into()),
            reason: "removal_unavailable".into(),
        }],
    };
    broker
        .persist_last_artifact_sweep_report(1234, ArtifactSweepScope::ClosedSession(77), &outcome)
        .unwrap();
    drop(broker);

    let mut reopened = storage.open(root.path()).unwrap();
    reopened.artifact_sweep_namespace.take();
    let report = reopened.last_artifact_sweep_report().unwrap().unwrap();
    assert!(reopened.artifact_sweep_namespace.get().is_none());
    assert_eq!(report.at_ms, 1234);
    assert_eq!(report.scope, "closed_session:77");
    assert!(!report.complete);
    assert_eq!(report.directories_reclaimed, 2);
    assert_eq!(report.entries_reclaimed, 7);
    assert_eq!(report.observed_logical_file_bytes, 4096);
    assert_eq!(report.preparation_cache_bytes_reclaimed, 512);
    assert_eq!(report.blockers.total, 1);
    assert_eq!(
        report.blockers.by_reason.get("removal_unavailable"),
        Some(&1)
    );

    let namespace = reopened
        .storage_context()
        .artifact_sweep_namespace()
        .unwrap();
    let key = scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_LAST_REPORT_KEY);
    reopened.store().meta_set(&key, "{").unwrap();
    assert!(reopened.last_artifact_sweep_report().is_err());
}

#[test]
fn last_artifact_sweep_report_write_failure_is_advisory() {
    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(root.path().join("README.md"), "fixture\n").unwrap();
    git(root.path(), &["add", "README.md"]);
    git(root.path(), &["commit", "-qm", "init"]);
    std::fs::create_dir_all(root.path().join(".aethyme")).unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root.path()).unwrap();
    let namespace = broker.storage_context().artifact_sweep_namespace().unwrap();
    let key = scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_LAST_REPORT_KEY);
    let quoted_key = key.replace('\'', "''");
    broker
        .store()
        .connection()
        .execute("DELETE FROM meta WHERE key = ?1", [&key])
        .unwrap();
    broker
        .store()
        .connection()
        .execute_batch(&format!(
            "CREATE TRIGGER reject_last_sweep_report BEFORE INSERT ON meta \
                 WHEN NEW.key = '{quoted_key}' BEGIN \
                 SELECT RAISE(ABORT, 'injected last-report write failure'); END;"
        ))
        .unwrap();

    let outcome = ArtifactSweepOutcome::no_work(false, None);
    assert!(!broker.record_last_artifact_sweep_report(1234, ArtifactSweepScope::Inline, &outcome,));
    assert_eq!(broker.last_artifact_sweep_report().unwrap(), None);
}
