//! Resuming journals written by earlier releases.

use super::*;

#[test]
fn an_old_environment_cache_journal_directs_archive_then_replan() {
    let digest = "a".repeat(64);
    let candidate = crate::GcEnvironmentCacheCandidate {
        path: "/host/environments/cache/builds/repo/component/digest".into(),
        repository: String::new(),
        component: "component".into(),
        digest: "digest".into(),
        cache_root: String::new(),
        cache_root_device: 0,
        cache_root_inode: 0,
        entry_device: 0,
        entry_inode: 0,
        cache_key: None,
        deletion_started: false,
        estimated_bytes: 1,
        estimated_inodes: None,
        last_used_at_ms: None,
        reason: "legacy fixture".into(),
    };
    let mut journal = GcJournal {
        schema_version: GC_PLAN_SCHEMA_VERSION,
        digest: digest.clone(),
        evaluated_at: 0,
        age_anchor_ms: Some(0),
        policy: crate::retention::RetentionPolicy::default(),
        remaining_rows: Vec::new(),
        remaining_files: Vec::new(),
        remaining_worktrees: Vec::new(),
        remaining_artifacts: Vec::new(),
        remaining_orphans: Vec::new(),
        remaining_gate_caches: Vec::new(),
        remaining_environment_caches: vec![candidate],
        remaining_checkpoint_pin_releases: Vec::new(),
        remaining_publication_exposure_expiries: Vec::new(),
        remaining_recovery_archives: Vec::new(),
        rows_removed: 0,
        files_completed: Vec::new(),
        sessions_cleaned: Vec::new(),
        artifacts_reclaimed: Vec::new(),
        orphans_removed: Vec::new(),
        gate_caches_reclaimed: Vec::new(),
        environment_caches_reclaimed: Vec::new(),
        checkpoint_pins_released: Vec::new(),
        publication_exposures_expired: Vec::new(),
        recovery_archives_removed: Vec::new(),
        files_skipped: Vec::new(),
        reclaimed_bytes: 0,
    };

    let action = gc_recovery_action(&journal, false).unwrap();
    assert_eq!(
        action,
        format!("aethyme broker gc abandon --confirm {digest}")
    );
    assert_eq!(journal.remaining_environment_caches.len(), 1);

    {
        let candidate = &mut journal.remaining_environment_caches[0];
        candidate.repository = "tmprepo".into();
        candidate.digest = "0123456789abcdef".into();
        candidate.path =
            "/host/environments/cache/builds/tmprepo/component/0123456789abcdef".into();
        candidate.cache_root = "/host/environments/cache".into();
        candidate.cache_root_device = 1;
        candidate.cache_root_inode = 2;
        candidate.entry_device = 1;
        candidate.entry_inode = 3;
    }
    let expected_abandon = format!("aethyme broker gc abandon --confirm {digest}");
    assert_eq!(
        gc_recovery_action(&journal, false).as_deref(),
        Some(expected_abandon.as_str()),
        "an identity-bound legacy candidate without its build lock still requires archive and replan"
    );

    journal.remaining_environment_caches[0].cache_key = Some(format!(
        "aethyme-env-build:/tmp/repo:component:0123456789abcdef{}",
        "a".repeat(48)
    ));
    let expected = format!("aethyme broker gc apply --confirm {digest}");
    assert_eq!(
        gc_recovery_action(&journal, false).as_deref(),
        Some(expected.as_str())
    );
}

#[test]
fn legacy_gc_journal_defaults_new_protection_work() {
    let mut policy = serde_json::to_value(RetentionPolicy::default()).unwrap();
    policy
        .as_object_mut()
        .unwrap()
        .remove("publication_exposure_days");
    let journal = serde_json::json!({
        "schema_version": GC_LEGACY_PLAN_SCHEMA_VERSION,
        "digest": "a".repeat(64),
        "evaluated_at": 1,
        "policy": policy,
        "remaining_rows": [],
        "remaining_files": [],
        "remaining_worktrees": [],
        "rows_removed": 0,
        "files_completed": [],
        "sessions_cleaned": [],
        "reclaimed_bytes": 0
    });
    let parsed: GcJournal = serde_json::from_value(journal).unwrap();
    assert_eq!(
        parsed.policy.publication_exposure_days,
        RetentionPolicy::default().publication_exposure_days
    );
    assert!(parsed.remaining_checkpoint_pin_releases.is_empty());
    assert!(parsed.remaining_publication_exposure_expiries.is_empty());
    assert_eq!(parsed.age_anchor_ms, None);
    assert_eq!(
        gc_journal_age_reference_ms(&parsed).unwrap(),
        parsed.evaluated_at
    );
    assert!(gc_journal_schema_is_resumable(parsed.schema_version));
}

#[test]
fn schema_four_gc_journals_require_the_bound_utc_day_anchor() {
    let evaluated_at = 42 * MILLIS_PER_DAY + 12_345;
    let mut plan: GcPlan = serde_json::from_value(serde_json::json!({
        "schema_version": GC_PLAN_SCHEMA_VERSION,
        "digest": "a".repeat(64),
        "evaluated_at": evaluated_at,
        "age_anchor_ms": utc_day_floor_ms(evaluated_at),
        "policy": RetentionPolicy::default(),
        "rows": [],
        "files": [],
        "worktrees": [],
        "artifacts": [],
        "orphans": [],
        "blockers": [],
        "estimated_reclaimable_bytes": 0,
        "estimated_retained_bytes": 0,
        "estimated_blocked_bytes": 0
    }))
    .unwrap();
    let journal = GcJournal::from(plan.clone());
    assert_eq!(
        gc_journal_age_reference_ms(&journal).unwrap(),
        utc_day_floor_ms(evaluated_at)
    );

    plan.age_anchor_ms = None;
    let missing = GcJournal::from(plan.clone());
    assert!(gc_journal_age_reference_ms(&missing).is_err());

    plan.age_anchor_ms = Some(utc_day_floor_ms(evaluated_at) - MILLIS_PER_DAY);
    let invalid = GcJournal::from(plan);
    assert!(gc_journal_age_reference_ms(&invalid).is_err());
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn gc_apply_resumes_legacy_schema_three_journal_without_age_anchor() {
    let (_fixture, mut broker, root, _initial_digest) = registered_orphan_fixture();
    let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
    std::fs::remove_file(&journal_path).unwrap();

    let mut legacy_plan = broker.gc_plan().unwrap();
    legacy_plan.schema_version = GC_LEGACY_PLAN_SCHEMA_VERSION;
    legacy_plan.age_anchor_ms = None;
    legacy_plan.finish_digest().unwrap();
    let digest = legacy_plan.digest.clone();
    write_journal(&journal_path, &GcJournal::from(legacy_plan)).unwrap();
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&journal_path).unwrap()).unwrap();
    assert_eq!(saved["schema_version"], GC_LEGACY_PLAN_SCHEMA_VERSION);
    assert!(saved.get("age_anchor_ms").is_none());

    let report = broker.gc_apply(&digest).unwrap();
    assert!(report.complete, "{report:?}");
    assert!(!root.exists());
    assert!(!journal_path.exists());
}
