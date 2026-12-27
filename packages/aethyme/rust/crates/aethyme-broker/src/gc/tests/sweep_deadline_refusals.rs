//! What the autonomous artifact sweep keeps, and what it records, when a lock,
//! a queue, the database or a checkout cannot be trusted.

use super::*;

/// Two closed checkouts with a cache each, swept in id order.
struct Two {
    _temporary: tempfile::TempDir,
    _storage: crate::test_storage::TestStorage,
    broker: Broker,
    root: PathBuf,
    first: (i64, PathBuf, PathBuf),
    second: (i64, PathBuf, PathBuf),
}

fn two() -> Two {
    let (temporary, storage, mut broker, root) = closed_artifact_sweep_fixture();
    let first = closed_artifact_cache(&mut broker, "first closed checkout");
    let second = closed_artifact_cache(&mut broker, "second closed checkout");
    enable_closed_artifact_sweep(&root);
    Two {
        _temporary: temporary,
        _storage: storage,
        broker,
        root,
        first,
        second,
    }
}

fn sweep(broker: &mut Broker, root: &Path, scope: ArtifactSweepScope) -> ArtifactSweepOutcome {
    let policy = load_retention_policy(root).unwrap();
    broker
        .sweep_artifacts_autonomously_with_deadlines(
            &policy,
            scope,
            None,
            None,
            None,
            ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
        )
        .unwrap()
        .0
}

fn drain(broker: &mut Broker, root: &Path) -> ArtifactSweepOutcome {
    sweep(broker, root, ArtifactSweepScope::Drain)
}

fn assert_blocked(outcome: &ArtifactSweepOutcome, reason: &str) {
    assert!(!outcome.complete, "{reason}: {outcome:?}");
    assert!(
        outcome.blockers.by_reason.contains_key(reason),
        "expected {reason}: {:?}",
        outcome.blockers.by_reason
    );
}

fn raw(broker: &mut Broker, key: &str) -> String {
    broker
        .artifact_sweep_meta_get(key)
        .unwrap()
        .unwrap_or_default()
}

fn queued(broker: &mut Broker) -> Vec<String> {
    decode_interrupted_paths(Some(&raw(broker, ARTIFACT_SWEEP_INTERRUPTED_KEY))).unwrap()
}

fn queue(broker: &mut Broker, paths: &[&Path]) {
    let paths = paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let value = encode_interrupted_paths(&paths).unwrap();
    broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, &value)
        .unwrap();
}

fn ignored_queue(path: &Path) -> String {
    serde_json::json!({
        "version": 1,
        "paths": [{"kind": "ignored_directory_root", "path": path}],
    })
    .to_string()
}

fn swept_events(broker: &mut Broker) -> String {
    broker
        .store()
        .connection()
        .prepare("SELECT payload_json FROM events WHERE kind = ?1 ORDER BY id")
        .unwrap()
        .query_map([crate::events::BROKER_GC_ARTIFACTS_SWEPT], |row| {
            row.get::<_, String>(0)
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn sql(broker: &mut Broker, statement: &str) {
    broker
        .store()
        .connection()
        .execute_batch(statement)
        .unwrap();
}

/// Run `action` while the sweep is part-way into removing `cache`.
fn while_removing(
    cache: &Path,
    action: impl FnOnce() + 'static,
) -> ArtifactSweepTestMutationInterrupt {
    let previous = ARTIFACT_SWEEP_TEST_MUTATION_INTERRUPT.with(|state| {
        state.replace(Some(ArtifactSweepTestMutation::RunBeforeRemoval {
            path: cache.to_path_buf(),
            action: Some(Box::new(action)),
        }))
    });
    ArtifactSweepTestMutationInterrupt { previous }
}

/// The path the sweep names a cache by.
fn swept_name(cache: &Path) -> PathBuf {
    cache.canonicalize().unwrap()
}

#[test]
fn an_unreadable_removal_queue_stops_every_cache_removal_and_is_preserved() {
    let mut f = two();
    f.broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, "relative/path")
        .unwrap();

    let outcome = drain(&mut f.broker, &f.root);

    assert_blocked(&outcome, "queue_invalid_or_oversized");
    assert_eq!(outcome.directories_reclaimed, 0);
    assert!(f.first.2.is_dir() && f.second.2.is_dir());
    assert_eq!(
        raw(&mut f.broker, ARTIFACT_SWEEP_INTERRUPTED_KEY),
        "relative/path"
    );
}

#[test]
fn an_unreadable_ignored_directory_queue_is_preserved_and_keeps_the_lap_open() {
    let mut f = two();
    f.broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY, "garbage")
        .unwrap();

    let outcome = drain(&mut f.broker, &f.root);

    assert_blocked(&outcome, "ignored_directory_queue_invalid_or_oversized");
    assert_eq!(
        raw(&mut f.broker, ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY),
        "garbage"
    );
}

#[test]
fn a_queued_path_whose_metadata_cannot_be_read_stays_queued() {
    let mut f = two();
    // A path through a regular file fails with "not a directory", which says
    // nothing about whether the tree is gone.
    let under_file = swept_name(&f.first.1).join("README.md/target");
    queue(&mut f.broker, &[&under_file]);
    let ignored = ignored_queue(&under_file);
    f.broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY, &ignored)
        .unwrap();

    let outcome = drain(&mut f.broker, &f.root);

    assert_blocked(&outcome, "metadata_unavailable");
    assert_blocked(&outcome, "ignored_directory_metadata_unavailable");
    assert_blocked(&outcome, "ignored_directory_sweep_disabled");
    assert_eq!(queued(&mut f.broker), [under_file.to_string_lossy()]);
    assert!(
        raw(&mut f.broker, ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY).contains("README.md/target")
    );
}

#[test]
fn a_queued_path_loses_its_removal_authority_or_is_held_without_touching_it() {
    let mut f = two();
    let worktree = swept_name(&f.first.1);
    let outside = f.root.parent().unwrap().join("outside/target");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("payload"), b"outside").unwrap();
    // Not an artifact name, so no longer removable.
    let source = worktree.join("sources");
    std::fs::create_dir_all(&source).unwrap();
    // An artifact name that is now a link out of the checkout.
    let link = worktree.join("nested");
    std::os::unix::fs::symlink(outside.parent().unwrap(), &link).unwrap();
    let through_link = link.join("target");
    queue(&mut f.broker, &[&outside, &source, &through_link]);

    let outcome = drain(&mut f.broker, &f.root);

    assert_blocked(&outcome, "symlink_component");
    assert!(outside.join("payload").is_file());
    assert!(source.is_dir());
    assert!(link.is_symlink());
    assert_eq!(queued(&mut f.broker), [through_link.to_string_lossy()]);
    let events = swept_events(&mut f.broker);
    assert!(events.contains("not_unattended_artifact"), "{events}");
    assert!(events.contains("outside_managed_worktrees"), "{events}");
}

#[test]
fn a_queued_cache_that_is_no_longer_git_ignored_is_kept_and_released() {
    let mut f = two();
    let cache = swept_name(&f.first.2);
    queue(&mut f.broker, &[&cache]);
    std::fs::write(f.first.1.join(".gitignore"), "/.aethyme/\n").unwrap();

    let outcome = drain(&mut f.broker, &f.root);

    assert!(cache.join("payload").is_file());
    assert!(queued(&mut f.broker).is_empty());
    assert!(outcome.complete, "{outcome:?}");
    let events = swept_events(&mut f.broker);
    assert!(events.contains("no_longer_git_ignored"), "{events}");
    assert!(!f.second.2.exists(), "the other checkout is unaffected");
}

#[test]
fn a_checkout_whose_ignore_rules_cannot_be_read_keeps_its_cache() {
    for ignored_sweep in [false, true] {
        let mut f = two();
        if ignored_sweep {
            enable_ignored_directory_sweep(&f.root);
        }
        let git_dir = std::fs::read_to_string(f.first.1.join(".git")).unwrap();
        let git_dir = PathBuf::from(git_dir.trim().strip_prefix("gitdir: ").unwrap());
        std::fs::write(git_dir.join("index"), b"not an index").unwrap();

        let outcome = drain(&mut f.broker, &f.root);

        assert_blocked(
            &outcome,
            if ignored_sweep {
                "ignored_directory_listing_unavailable"
            } else {
                "git_ignore_check_unavailable"
            },
        );
        assert!(f.first.2.is_dir(), "ignored_sweep={ignored_sweep}");
        assert!(!f.second.2.exists(), "ignored_sweep={ignored_sweep}");
    }
}

#[test]
fn a_session_row_whose_folder_cannot_be_inspected_keeps_the_checkout() {
    let mut f = two();
    let broken = f.root.join("README.md/checkout");
    f.broker
        .store()
        .connection()
        .execute(
            "UPDATE sessions SET worktree_path = ?1 WHERE id = ?2",
            rusqlite::params![broken.to_string_lossy(), f.first.0],
        )
        .unwrap();

    let outcome = drain(&mut f.broker, &f.root);

    assert_blocked(&outcome, "worktree_metadata_unavailable");
    assert!(f.first.2.is_dir());
    assert!(!f.second.2.exists());
}

#[test]
fn a_row_that_changes_during_the_pass_is_not_acted_on() {
    let changes = [
        "UPDATE sessions SET updated_at = updated_at + 1",
        "UPDATE sessions SET cleanup_state = 'open', status = 'active'",
        "UPDATE sessions SET cleanup_state = 'cleaned'",
        "UPDATE sessions SET branch = 'agent/moved'",
        "UPDATE sessions SET origin = 'adopted'",
        "UPDATE sessions SET worktree_path = worktree_path || '-moved'",
    ];
    for change in changes {
        let mut f = two();
        let database = f.root.join(".aethyme/broker.db");
        let update = format!("{change} WHERE id = {}", f.second.0);
        let _hook = while_removing(&swept_name(&f.first.2), move || {
            rusqlite::Connection::open(database)
                .unwrap()
                .execute_batch(&update)
                .unwrap();
        });

        let outcome = drain(&mut f.broker, &f.root);

        assert!(!f.first.2.exists(), "{change}");
        assert!(f.second.2.join("payload").is_file(), "{change}");
        assert_blocked(&outcome, "closed_checkout_session_changed");
        assert!(queued(&mut f.broker).is_empty(), "{change}");
    }
}

#[test]
fn a_live_session_that_takes_over_the_folder_during_the_pass_keeps_it() {
    let mut f = two();
    let database = f.root.join(".aethyme/broker.db");
    let folder = f.second.1.to_string_lossy().into_owned();
    let _hook = while_removing(&swept_name(&f.first.2), move || {
        rusqlite::Connection::open(database)
            .unwrap()
            .execute(
                "INSERT INTO sessions (
                     worktree_path, branch, origin, status, cleanup_state,
                     created_at, updated_at, last_activity_at
                 ) VALUES (?1, 'agent/alias', 'adopted', 'active', 'open', 1, 1, 1)",
                [folder],
            )
            .unwrap();
    });

    let outcome = drain(&mut f.broker, &f.root);

    assert_blocked(&outcome, "closed_checkout_ownership_or_live_alias_changed");
    assert!(f.second.2.join("payload").is_file());
}

#[test]
fn turning_strict_cleanup_on_during_a_pass_stops_the_next_removal() {
    let mut f = two();
    let config = f.root.join(".aethyme/config.toml");
    let _hook = while_removing(&swept_name(&f.first.2), move || {
        std::fs::write(config, "[cleanup]\nauto_remove = false\nstrict = true\n").unwrap();
    });

    let outcome = drain(&mut f.broker, &f.root);

    assert_blocked(&outcome, "cleanup_policy_requires_manual_removal");
    assert!(!f.first.2.exists());
    assert!(f.second.2.join("payload").is_file());
}

#[test]
fn a_busy_or_unusable_lifecycle_lock_records_no_removal_intent() {
    for unusable in [false, true] {
        let mut f = two();
        let lock = f.root.join(".aethyme/run/worktree-lifecycle.lock");
        let held = if unusable {
            if let Err(error) = std::fs::remove_file(&lock) {
                assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
            }
            std::fs::create_dir_all(&lock).unwrap();
            None
        } else {
            Some(
                crate::file_lock::try_acquire_repository_lifecycle_lock(&f.root, "gc-test")
                    .unwrap()
                    .unwrap(),
            )
        };

        let outcome = drain(&mut f.broker, &f.root);

        assert_blocked(
            &outcome,
            if unusable {
                "worktree_lifecycle_unavailable"
            } else {
                "worktree_lifecycle_contended"
            },
        );
        assert!(f.first.2.is_dir() && f.second.2.is_dir());
        assert!(queued(&mut f.broker).is_empty());
        drop(held);
    }
}

#[test]
fn an_unreadable_artifact_use_inventory_keeps_that_checkout() {
    let mut f = two();
    let mut producer =
        managed_test_artifact_producer(&f.root, &f.first.1, f.first.0, "gc-test:inventory");
    producer.finish_not_started().unwrap();
    drop(producer);
    let markers = std::fs::read_dir(f.root.join(".aethyme/run/artifact-use"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().ends_with(".markers"))
        .unwrap();
    std::fs::write(markers.join("unexpected"), b"x").unwrap();

    let outcome = drain(&mut f.broker, &f.root);

    assert_blocked(&outcome, "artifact_use_inventory_unavailable");
    assert!(f.first.2.join("payload").is_file());
    assert!(!f.second.2.exists());
}

#[test]
fn a_full_removal_queue_refuses_a_new_removal() {
    let mut f = two();
    let live = f.broker.start_worktree("live holder", None).unwrap();
    let live = PathBuf::from(live.worktree_path);
    let held = (0..ARTIFACT_SWEEP_INTERRUPTED_PATHS_MAX)
        .map(|index| {
            let path = live.join(format!("held-{index}/target"));
            std::fs::create_dir_all(&path).unwrap();
            path
        })
        .collect::<Vec<_>>();
    queue(
        &mut f.broker,
        &held.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
    );

    let outcome = drain(&mut f.broker, &f.root);

    assert_blocked(&outcome, "queue_capacity_exceeded");
    assert_blocked(&outcome, "live_session");
    assert!(f.first.2.is_dir() && f.second.2.is_dir());
    assert_eq!(queued(&mut f.broker).len(), held.len());
    assert!(held.iter().all(|path| path.is_dir()));
}

#[test]
fn a_cache_is_not_unlinked_when_its_removal_intent_cannot_be_written() {
    let mut f = two();
    f.broker.ensure_artifact_sweep_namespace().unwrap();
    sql(
        &mut f.broker,
        "CREATE TRIGGER refuse_intent BEFORE INSERT ON meta
         WHEN NEW.key LIKE '%interrupted_path' AND NEW.value != ''
         BEGIN SELECT RAISE(ABORT, 'injected'); END;",
    );
    let policy = load_retention_policy(&f.root).unwrap();

    let error = f
        .broker
        .sweep_artifacts_autonomously_with_deadlines(
            &policy,
            ArtifactSweepScope::Drain,
            None,
            None,
            None,
            ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
        )
        .unwrap_err();

    assert!(error.to_string().contains("injected"), "{error}");
    assert!(f.first.2.join("payload").is_file());
    assert!(f.second.2.join("payload").is_file());
}

#[test]
fn a_removal_whose_completion_cannot_be_recorded_is_settled_by_the_next_pass() {
    let mut f = two();
    let first = swept_name(&f.first.2);
    let database = f.root.join(".aethyme/broker.db");
    // FAIL keeps the row in `failed`, so only the first such write is refused.
    let _hook = while_removing(&first, move || {
        rusqlite::Connection::open(database)
            .unwrap()
            .execute_batch(
                "CREATE TABLE failed (once INTEGER);
                 CREATE TRIGGER refuse_completion BEFORE UPDATE ON meta
                 WHEN NEW.key LIKE '%interrupted_path' AND NEW.value = ''
                      AND NOT EXISTS (SELECT 1 FROM failed)
                 BEGIN INSERT INTO failed VALUES (1); SELECT RAISE(FAIL, 'injected'); END;",
            )
            .unwrap();
    });

    let outcome = sweep(
        &mut f.broker,
        &f.root,
        ArtifactSweepScope::ClosedSession(f.first.0),
    );

    assert_blocked(&outcome, "queue_update_unavailable");
    assert!(!first.exists());
    assert_eq!(queued(&mut f.broker), [first.to_string_lossy()]);

    let outcome = drain(&mut f.broker, &f.root);
    assert!(outcome.complete, "{outcome:?}");
    assert!(queued(&mut f.broker).is_empty());
}

#[test]
fn a_held_gc_lock_removes_nothing_and_says_what_stays_pending() {
    let cases = [
        (ArtifactSweepScope::Inline, true),
        (ArtifactSweepScope::Drain, false),
        (ArtifactSweepScope::AutomaticContinuation, false),
        (ArtifactSweepScope::ClosedSession(1), false),
    ];
    for (scope, complete) in cases {
        let mut f = two();
        let _lock = GcLock::acquire(&f.root).unwrap();

        let outcome = sweep(&mut f.broker, &f.root, scope);

        assert_eq!(outcome.complete, complete, "{scope:?}");
        assert_eq!(outcome.directories_reclaimed, 0, "{scope:?}");
        assert!(f.first.2.is_dir() && f.second.2.is_dir(), "{scope:?}");
        let requested = raw(&mut f.broker, ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY);
        assert_eq!(
            !matches!(requested.as_str(), "" | "0"),
            matches!(scope, ArtifactSweepScope::ClosedSession(_)),
            "{scope:?}: {requested}"
        );
    }
}

#[test]
fn strict_cleanup_pauses_the_cache_lane_even_when_the_gc_lock_is_held() {
    for locked in [false, true] {
        let mut f = two();
        std::fs::write(
            f.root.join(".aethyme/config.toml"),
            "[cleanup]\nauto_remove = false\nstrict = true\n",
        )
        .unwrap();
        let lock = locked.then(|| GcLock::acquire(&f.root).unwrap());

        let outcome = sweep(&mut f.broker, &f.root, ArtifactSweepScope::Inline);

        assert!(!outcome.complete);
        assert_eq!(outcome.auto_cleanup.is_none(), locked);
        assert!(f.first.2.is_dir() && f.second.2.is_dir());
        let progress = raw(&mut f.broker, ARTIFACT_SWEEP_PROGRESS_KEY);
        assert_eq!(!progress.is_empty(), !locked, "{progress}");
        drop(lock);
    }
}

#[test]
fn a_failed_retirement_request_does_not_stop_the_cache_sweep() {
    let mut f = two();
    f.broker.ensure_artifact_sweep_namespace().unwrap();
    sql(
        &mut f.broker,
        "CREATE TRIGGER refuse_retirement BEFORE INSERT ON meta
         WHEN NEW.key LIKE '%session_retirement_state'
         BEGIN SELECT RAISE(ABORT, 'injected'); END;",
    );

    drain(&mut f.broker, &f.root);

    assert!(!f.first.2.exists() && !f.second.2.exists());
}

/// An ignored directory with data in each checkout, and the ignored sweep on.
fn with_ignored_data() -> (Two, PathBuf) {
    let f = two();
    enable_ignored_directory_sweep(&f.root);
    let (data, _) = unknown_ignored_directory(&f.first.1);
    let data = data.canonicalize().unwrap();
    (f, data)
}

#[test]
fn ignored_data_is_kept_when_the_checkout_is_pinned_or_its_cohort_unknown() {
    for pinned in [true, false] {
        let (mut f, data) = with_ignored_data();
        if pinned {
            std::fs::write(
                f.root.join(".aethyme/config.toml"),
                "[cleanup]\nauto_remove = false\nstrict = false\n\
                 ignored_directory_sweep = true\nkeep = [\"**\"]\n",
            )
            .unwrap();
        } else {
            set_cohort_resolution_error(&mut f.broker, f.second.0, Some("injected"));
        }

        let outcome = drain(&mut f.broker, &f.root);

        if pinned {
            assert_blocked(&outcome, "checkout_pinned_by_cleanup_policy");
        } else {
            assert_blocked(&outcome, "closed_checkout_path_resolution_unavailable");
            assert_blocked(&outcome, "closed_checkout_cohort_unavailable");
        }
        assert!(
            data.join("unique-dataset.sqlite").is_file(),
            "pinned={pinned}"
        );
    }
}

#[test]
fn a_queued_ignored_directory_that_is_no_longer_opaque_is_kept() {
    let (mut f, data) = with_ignored_data();
    git(
        &f.first.1,
        &["add", "-f", "ignored-data/unique-dataset.sqlite"],
    );
    let value = ignored_queue(&data);
    f.broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY, &value)
        .unwrap();

    let outcome = drain(&mut f.broker, &f.root);

    assert_blocked(&outcome, "ignored_directory_not_currently_opaque");
    assert!(data.join("unique-dataset.sqlite").is_file());
    assert!(
        raw(&mut f.broker, ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY).contains("ignored-data")
    );
}

#[test]
fn a_queued_ignored_directory_outside_every_checkout_is_dropped_untouched() {
    let mut f = two();
    enable_ignored_directory_sweep(&f.root);
    let outside = f.root.parent().unwrap().join("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("payload"), b"outside").unwrap();
    let value = ignored_queue(&outside);
    f.broker
        .artifact_sweep_meta_set(ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY, &value)
        .unwrap();

    drain(&mut f.broker, &f.root);

    assert!(outside.join("payload").is_file());
    assert!(!raw(&mut f.broker, ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY).contains("elsewhere"));
    let events = swept_events(&mut f.broker);
    assert!(events.contains("outside_managed_worktrees"), "{events}");
}
