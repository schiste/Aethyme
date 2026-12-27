//! What `gc apply` refuses, retains and records when the reviewed plan no
//! longer describes what is on disk or in the database. Each test writes the
//! journal an interrupted apply would have left, then resumes it.

use super::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

struct Apply {
    _temporary: tempfile::TempDir,
    _storage: crate::test_storage::TestStorage,
    broker: Broker,
    root: PathBuf,
    session: i64,
    worktree: PathBuf,
    cache: PathBuf,
    journal: GcJournal,
}

/// A closed checkout with one cache, and a confirmed journal with no work.
fn apply() -> Apply {
    let (temporary, storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session, worktree, cache) = closed_artifact_cache(&mut broker, "closed checkout");
    let mut journal = GcJournal::from(broker.gc_plan().unwrap());
    journal.remaining_checkpoint_pin_releases.clear();
    journal.remaining_publication_exposure_expiries.clear();
    journal.remaining_rows.clear();
    journal.remaining_files.clear();
    journal.remaining_worktrees.clear();
    journal.remaining_artifacts.clear();
    journal.remaining_gate_caches.clear();
    journal.remaining_environment_caches.clear();
    journal.remaining_orphans.clear();
    journal.remaining_recovery_archives.clear();
    Apply {
        _temporary: temporary,
        _storage: storage,
        broker,
        root,
        session,
        worktree,
        cache,
        journal,
    }
}

impl Apply {
    fn path(&self) -> PathBuf {
        self.root.join(".aethyme/gc-journal.json")
    }

    fn save(&self) {
        write_journal(&self.path(), &self.journal).unwrap();
    }

    fn run(&mut self) -> GcApplyReport {
        self.save();
        let digest = self.journal.digest.clone();
        self.broker.gc_apply(&digest).unwrap()
    }

    fn pending(&self) -> GcJournal {
        load_journal(&self.path()).unwrap().unwrap()
    }

    fn sql(&mut self, statement: &str) {
        self.broker
            .store()
            .connection()
            .execute_batch(statement)
            .unwrap();
    }

    fn artifact(&mut self, worktree: &Path, relative: &str) {
        self.journal.remaining_artifacts.push(
            serde_json::from_value(json!({
                "session_id": self.session,
                "worktree_path": worktree,
                "relative_dir": relative,
                "estimated_bytes": 7,
                "idle_days": 0,
            }))
            .unwrap(),
        );
    }

    fn cache_candidate(&mut self) {
        let worktree = self.worktree.clone();
        self.artifact(&worktree, "target");
    }

    fn worktree_candidate(&mut self) {
        let session = self.broker.store().session(self.session).unwrap();
        let item = self
            .broker
            .cleanup_plan()
            .unwrap()
            .worktrees
            .into_iter()
            .find(|item| item.session_id == self.session)
            .unwrap();
        self.journal.remaining_worktrees.push(
            serde_json::from_value(json!({
                "session_id": self.session,
                "worktree_path": session.worktree_path,
                "worktree_present": true,
                "branch_ref": item.branch_ref,
                "branch_tip": item.branch_tip,
                "estimated_bytes": 11,
                "closed_at": 1,
            }))
            .unwrap(),
        );
    }
}

fn assert_failure(report: &GcApplyReport, text: &str) {
    assert!(
        report.failures.iter().any(|line| line.contains(text)),
        "expected {text:?}: {:?}",
        report.failures
    );
}

#[test]
fn a_confirmation_that_does_not_name_the_reviewed_plan_changes_nothing() {
    let mut f = apply();
    for confirm in ["abc".to_string(), "z".repeat(64)] {
        assert!(matches!(
            f.broker.gc_apply(&confirm),
            Err(BrokerOpError::GcConfirmationNotSha256)
        ));
    }
    let other = "0".repeat(64);
    assert!(matches!(
        f.broker.gc_apply(&other),
        Err(BrokerOpError::GcConfirmationMismatch { .. })
    ));
    assert!(!f.path().exists(), "a refused plan is never journaled");

    f.cache_candidate();
    f.save();
    let saved = std::fs::read(f.path()).unwrap();
    assert!(matches!(
        f.broker.gc_apply(&other),
        Err(BrokerOpError::GcResumeConfirmationMismatch { .. })
    ));

    assert_eq!(std::fs::read(f.path()).unwrap(), saved);
    assert!(f.cache.join("payload").is_file());
}

#[test]
fn a_journal_of_an_unknown_schema_is_neither_resumed_nor_offered_for_abandon() {
    let mut f = apply();
    f.cache_candidate();
    f.journal.schema_version = 99;
    f.save();
    let digest = f.journal.digest.clone();

    let error = f.broker.gc_apply(&digest).unwrap_err();

    assert!(
        matches!(&error, BrokerOpError::InvalidGcJournal { reason }
            if reason.contains("cannot be safely resumed or abandoned")),
        "{error:?}"
    );
    assert!(f.cache.join("payload").is_file());
}

#[test]
fn a_spent_budget_leaves_every_step_journaled() {
    let mut f = apply();
    f.cache_candidate();
    f.worktree_candidate();
    f.save();
    let digest = f.journal.digest.clone();

    let report = f.broker.gc_apply_bounded(&digest, Some(0)).unwrap();

    assert!(!report.complete);
    assert!(report.deadline_reached);
    assert!(report.recovery_action.is_some());
    assert!(f.cache.join("payload").is_file());
    assert_eq!(f.pending().remaining_artifacts.len(), 1);
    assert_eq!(f.pending().remaining_worktrees.len(), 1);
}

#[test]
fn pins_and_exposures_that_changed_or_cannot_be_written_are_not_reported_done() {
    for broken in [false, true] {
        let mut f = apply();
        f.journal.remaining_checkpoint_pin_releases.push(
            serde_json::from_value(json!({
                "session_id": f.session,
                "queue_entry_id": 4040,
                "recorded_at": 1,
                "estimated_bytes": 1,
                "reason": "fixture",
            }))
            .unwrap(),
        );
        f.journal.remaining_publication_exposure_expiries.push(
            serde_json::from_value(json!({
                "exposure_id": 4040,
                "queue_entry_id": 4040,
                "created_at": 1,
                "age_days": 9,
                "reason": "fixture",
            }))
            .unwrap(),
        );
        if broken {
            f.sql("DROP TABLE gc_checkpoint_pin_releases; DROP TABLE entry_path_exposures;");
        }

        let report = f.run();

        assert!(report.checkpoint_pins_released.is_empty());
        assert!(report.publication_exposures_expired.is_empty());
        if broken {
            assert!(!report.complete);
            assert_failure(&report, "checkpoint pin release failed");
            assert_failure(&report, "publication exposure 4040 expiry failed");
            assert_eq!(f.pending().remaining_checkpoint_pin_releases.len(), 1);
            assert_eq!(f.pending().remaining_publication_exposure_expiries.len(), 1);
        } else {
            assert!(report.complete, "{report:?}");
            assert_failure(&report, "checkpoint pin changed");
            assert_failure(&report, "publication exposure 4040 changed");
        }
    }
}

#[test]
fn a_reviewed_pin_and_exposure_are_released_exactly_once() {
    let mut f = apply();
    let session = f.session;
    f.sql(&format!(
        "INSERT INTO merge_queue (id, session_id, head_commit, base_commit, created_at, updated_at)
             VALUES (77, {session}, 'head', 'base', 1, 1);
         UPDATE sessions SET status = 'cleaned', accepted_queue_entry_id = 77 WHERE id = {session};
         INSERT INTO entry_path_exposures (id, queue_entry_id, promotion_sha, paths_json, created_at)
             VALUES (5, 77, 'sha', '[\"a\"]', 1);"
    ));
    f.journal.remaining_checkpoint_pin_releases =
        f.broker.store().gc_checkpoint_pin_candidates().unwrap();
    f.journal.remaining_publication_exposure_expiries.push(
        serde_json::from_value(json!({
            "exposure_id": 5,
            "queue_entry_id": 77,
            "created_at": 1,
            "age_days": 9,
            "reason": "fixture",
        }))
        .unwrap(),
    );

    let report = f.run();

    assert!(report.complete, "{report:?}");
    assert_eq!(report.checkpoint_pins_released, [session]);
    assert_eq!(report.publication_exposures_expired, [5]);
    assert!(
        f.broker
            .store()
            .gc_checkpoint_pin_candidates()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_row_that_changed_since_review_is_not_deleted() {
    let mut f = apply();
    f.broker
        .store()
        .append_event("test.old", None, None)
        .unwrap();
    f.sql("UPDATE events SET ts = 1 WHERE kind = 'test.old'");
    let plan = f.broker.gc_plan().unwrap();
    assert!(!plan.rows.is_empty());
    f.journal.remaining_rows = plan.rows.clone();
    f.sql("UPDATE events SET payload_json = 'edited' WHERE kind = 'test.old'");
    f.save();
    let digest = f.journal.digest.clone();

    let error = f.broker.gc_apply(&digest).unwrap_err();

    assert!(
        error.to_string().contains("changed") || error.to_string().contains("eligib"),
        "{error}"
    );
    assert_eq!(f.pending().remaining_rows.len(), plan.rows.len());
}

#[test]
fn reviewed_rows_are_deleted_and_counted() {
    let mut f = apply();
    f.broker
        .store()
        .append_event("test.old", None, None)
        .unwrap();
    f.sql("UPDATE events SET ts = 1 WHERE kind = 'test.old'");
    let plan = f.broker.gc_plan().unwrap();
    f.journal.remaining_rows = plan.rows.clone();

    let report = f.run();

    assert!(report.complete, "{report:?}");
    assert_eq!(report.rows_removed, plan.rows.len());
    assert!(report.reclaimed_bytes > 0);
    assert!(!f.path().exists());
}

#[test]
fn a_cache_candidate_that_no_longer_qualifies_is_retained_with_its_reason() {
    let cases = [
        ("escapes its worktree", "escape"),
        ("is no longer git-ignored", "tracked"),
        ("no longer a reclaimable build directory", "kind"),
        ("its checkout disappeared", "checkout"),
        ("checkout session changed", "session"),
        ("is live again", "live"),
        ("a live session now works in", "alias"),
    ];
    for (reason, case) in cases {
        let mut f = apply();
        let session = f.session;
        match case {
            "escape" => {
                let worktree = f.worktree.clone();
                f.artifact(&worktree, "../target");
            }
            "tracked" => {
                std::fs::write(f.worktree.join(".gitignore"), "/.aethyme/\n").unwrap();
                f.cache_candidate();
            }
            "kind" => {
                unknown_ignored_directory(&f.worktree);
                let worktree = f.worktree.clone();
                f.artifact(&worktree, "ignored-data");
            }
            "checkout" => {
                let outside = f.root.parent().unwrap().join("plain");
                std::fs::create_dir_all(outside.join("target")).unwrap();
                f.artifact(&outside, "target");
            }
            "session" => {
                f.sql(&format!(
                    "UPDATE sessions SET cleanup_state = 'cleaned' WHERE id = {session}"
                ));
                f.cache_candidate();
            }
            "live" => {
                f.sql(&format!(
                    "UPDATE sessions SET status = 'active', cleanup_state = 'open'
                     WHERE id = {session}"
                ));
                f.cache_candidate();
            }
            _ => {
                let live = f.broker.start_worktree("live holder", None).unwrap();
                let live = PathBuf::from(live.worktree_path);
                std::fs::create_dir_all(live.join("target")).unwrap();
                f.artifact(&live, "target");
            }
        }

        let report = f.run();

        assert_failure(&report, reason);
        assert!(report.artifacts_reclaimed.is_empty(), "{case}");
        assert!(report.complete, "{case}: {report:?}");
        assert!(f.cache.join("payload").is_file(), "{case}");
    }
}

#[test]
fn a_cache_that_is_already_gone_is_dropped_without_claiming_its_bytes() {
    let mut f = apply();
    f.cache_candidate();
    std::fs::remove_dir_all(&f.cache).unwrap();

    let report = f.run();

    assert!(report.complete, "{report:?}");
    assert!(report.artifacts_reclaimed.is_empty());
    assert_eq!(report.reclaimed_bytes, 0);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
}

#[test]
fn a_cache_in_use_or_of_unknown_use_stays_journaled() {
    let cases = [
        ("checkout lifecycle is contended", "contended"),
        ("checkout lifecycle is unavailable", "unavailable"),
        ("artifact-use claim is contended", "producer"),
        ("an active or unknown gate use was found", "abandoned"),
        ("artifact-use inventory failed", "inventory"),
    ];
    for (reason, case) in cases {
        let mut f = apply();
        f.cache_candidate();
        let lock = f.root.join(".aethyme/run/worktree-lifecycle.lock");
        let mut held_lock = None;
        let mut held_use = None;
        match case {
            "contended" => {
                held_lock = Some(
                    crate::file_lock::try_acquire_repository_lifecycle_lock(&f.root, "gc-test")
                        .unwrap()
                        .unwrap(),
                );
            }
            "unavailable" => {
                if let Err(error) = std::fs::remove_file(&lock) {
                    assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
                }
                std::fs::create_dir_all(&lock).unwrap();
            }
            "producer" => {
                held_use = Some(managed_test_artifact_producer(
                    &f.root,
                    &f.worktree,
                    f.session,
                    "gc-test:apply",
                ));
            }
            "abandoned" => drop(managed_test_artifact_producer(
                &f.root,
                &f.worktree,
                f.session,
                "gc-test:apply",
            )),
            _ => {
                let mut producer = managed_test_artifact_producer(
                    &f.root,
                    &f.worktree,
                    f.session,
                    "gc-test:apply",
                );
                producer.finish_not_started().unwrap();
                drop(producer);
                let markers = std::fs::read_dir(f.root.join(".aethyme/run/artifact-use"))
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .find(|path| path.to_string_lossy().ends_with(".markers"))
                    .unwrap();
                std::fs::write(markers.join("unexpected"), b"x").unwrap();
            }
        }

        let report = f.run();

        assert_failure(&report, reason);
        assert!(!report.complete, "{case}");
        assert_eq!(f.pending().remaining_artifacts.len(), 1, "{case}");
        assert!(f.cache.join("payload").is_file(), "{case}");
        drop(held_lock);
        drop(held_use);
    }
}

#[test]
fn a_bounded_resume_removes_the_reviewed_cache() {
    let mut f = apply();
    f.cache_candidate();
    f.save();
    let digest = f.journal.digest.clone();

    let report = f.broker.gc_apply_bounded(&digest, Some(3_600_000)).unwrap();

    assert!(report.complete, "{report:?}");
    assert_eq!(report.artifacts_reclaimed.len(), 1);
    assert_eq!(report.reclaimed_bytes, 7);
    assert!(!f.cache.exists());
}

#[test]
fn a_cache_that_cannot_be_unlinked_is_reported_and_not_counted() {
    let mut f = apply();
    f.cache_candidate();
    let locked = f.cache.join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::write(locked.join("inner"), b"x").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

    let report = f.run();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();

    assert_failure(&report, "target: ");
    assert!(report.artifacts_reclaimed.is_empty());
    assert_eq!(report.reclaimed_bytes, 0);
    assert!(locked.join("inner").is_file());
}

#[test]
fn a_reviewed_checkout_is_kept_when_it_is_live_or_its_provenance_moved() {
    let cases = [
        ("checkout of a live session", "live"),
        ("cleanup provenance changed", "tip"),
    ];
    for (reason, case) in cases {
        let mut f = apply();
        f.worktree_candidate();
        if case == "live" {
            let session = f.session;
            f.sql(&format!(
                "UPDATE sessions SET status = 'active', cleanup_state = 'open'
                 WHERE id = {session}"
            ));
        } else {
            f.journal.remaining_worktrees[0].branch_tip = Some("0".repeat(40));
        }

        let report = f.run();

        assert_failure(&report, reason);
        assert!(report.sessions_cleaned.is_empty(), "{case}");
        assert!(f.worktree.join("README.md").is_file(), "{case}");
        assert_eq!(report.complete, case == "live", "{case}");
    }
}

#[test]
fn recovery_archive_candidates_are_reproved_before_removal() {
    let mut f = apply();
    let directory = f.root.parent().unwrap().join("not-an-archive");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("payload"), b"keep").unwrap();
    for path in [directory.clone(), directory.join("missing")] {
        f.journal.remaining_recovery_archives.push(
            serde_json::from_value(json!({
                "path": path,
                "session_id": f.session,
                "head": "0".repeat(40),
                "created_at_ms": 1,
                "landed": true,
                "estimated_bytes": 9,
                "reason": "fixture",
            }))
            .unwrap(),
        );
    }

    let report = f.run();

    assert_failure(&report, "review a new GC plan");
    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert!(report.recovery_archives_removed.is_empty());
    assert!(directory.join("payload").is_file());
}

#[test]
fn a_gate_cache_entry_outside_the_cache_is_refused_and_a_missing_one_is_dropped() {
    let mut f = apply();
    let storage = f.broker.storage_context().gate_storage_locations();
    let location = crate::gate_cache_gc::location_in(&f.root, &storage).unwrap();
    let outside = f.root.parent().unwrap().join("outside-cache");
    std::fs::create_dir_all(&outside).unwrap();
    for (entry, path) in [
        ("elsewhere", outside.clone()),
        ("absent", location.root.join("absent")),
    ] {
        f.journal.remaining_gate_caches.push(
            serde_json::from_value(json!({
                "entry": entry,
                "cache_key": entry,
                "path": path,
                "estimated_bytes": 3,
                "last_used_at_ms": 1,
                "age_days": 9,
                "reason": "fixture",
            }))
            .unwrap(),
        );
    }

    let report = f.run();

    assert_failure(&report, "is not an entry of this repository's gate cache");
    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert!(report.gate_caches_reclaimed.is_empty());
    assert!(outside.is_dir());
}

#[test]
fn environment_cache_candidates_that_cannot_be_proven_stay_journaled() {
    let mut f = apply();
    let unbound = json!({
        "path": "/nowhere/unbound",
        "component": "component",
        "digest": "d".repeat(64),
        "estimated_bytes": 3,
        "reason": "fixture",
    });
    let mut bound = unbound.clone();
    bound["path"] = json!("/nowhere/bound");
    bound["repository"] = json!("repository");
    bound["cache_root"] = json!(f.root.join("no-cache-root"));
    f.journal.remaining_environment_caches = vec![
        serde_json::from_value(unbound).unwrap(),
        serde_json::from_value(bound).unwrap(),
    ];

    let report = f.run();

    assert!(!report.complete);
    assert_failure(&report, "predates filesystem-identity binding");
    assert_failure(&report, "/nowhere/bound: ");
    assert!(report.environment_caches_reclaimed.is_empty());
    assert_eq!(f.pending().remaining_environment_caches.len(), 2);
}

#[test]
fn a_reviewed_checkout_that_cannot_be_removed_stays_journaled() {
    let mut f = apply();
    f.worktree_candidate();
    let parent = f.worktree.parent().unwrap().to_path_buf();
    let mode = std::fs::metadata(&parent).unwrap().permissions();
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o500)).unwrap();

    let report = f.run();
    std::fs::set_permissions(&parent, mode).unwrap();

    assert_failure(&report, &format!("session {}: ", f.session));
    assert!(!report.complete);
    assert!(report.sessions_cleaned.is_empty());
    assert_eq!(f.pending().remaining_worktrees.len(), 1);
    // The folder cannot leave its read-only parent. Its contents may already
    // be gone, so the journal entry is what records the unfinished removal.
    assert!(f.worktree.is_dir());
}

#[test]
fn an_orphan_root_that_is_already_gone_is_dropped_without_claiming_it() {
    let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
    std::fs::remove_dir_all(&root).unwrap();

    let report = broker.gc_apply(&digest).unwrap();

    assert!(report.complete, "{report:?}");
    assert!(report.orphans_removed.is_empty());
    assert_eq!(report.reclaimed_bytes, 0);
}
