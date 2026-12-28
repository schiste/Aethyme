//! How a sweep divides its time, and when space is short.

use super::*;
use crate::disk_headroom::SweepUrgency;

#[test]
fn foreground_sweep_reserves_checkout_time_inside_the_existing_budget() {
    let started_at = Instant::now();
    let budget_ms = 60_000;
    let reserve = foreground_checkout_cleanup_reserve(budget_ms, ArtifactSweepScope::Drain, true);
    let deadlines = artifact_sweep_deadlines(started_at, budget_ms, reserve, None, None, None);

    assert_eq!(reserve, Duration::from_secs(30));
    assert_eq!(
        deadlines.discovery,
        started_at + Duration::from_secs(30),
        "cache discovery uses only the first part of the sweep budget"
    );
    assert_eq!(deadlines.removal, deadlines.discovery);
    assert_eq!(
        deadlines.checkout_cleanup,
        started_at + Duration::from_secs(60),
        "checkout cleanup retains the budget's original end"
    );
    assert_eq!(
        deadlines
            .checkout_cleanup
            .duration_since(deadlines.discovery),
        reserve,
        "the cleanup tranche is reserved inside, not added to, the command budget"
    );

    assert_eq!(
        foreground_checkout_cleanup_reserve(100, ArtifactSweepScope::Drain, true),
        Duration::from_millis(50),
        "a small pass splits its budget without exceeding half"
    );
    assert_eq!(
        foreground_checkout_cleanup_reserve(60_000, ArtifactSweepScope::Drain, false),
        Duration::ZERO,
        "disabled checkout cleanup does not reduce cache time"
    );
    assert_eq!(
        foreground_checkout_cleanup_reserve(
            60_000,
            ArtifactSweepScope::AutomaticContinuation,
            true
        ),
        Duration::ZERO,
        "the cache-only continuation has no foreground cleanup tranche"
    );

    let override_deadline = started_at + Duration::from_secs(1);
    let overridden = artifact_sweep_deadlines(
        started_at,
        budget_ms,
        reserve,
        Some(override_deadline),
        None,
        None,
    );
    assert_eq!(
        overridden.checkout_cleanup, override_deadline,
        "the existing test deadline override still caps both lanes"
    );
    let cache_deadline = started_at - Duration::from_millis(1);
    let later_cleanup_deadline = started_at + Duration::from_secs(30);
    let split = artifact_sweep_deadlines(
        started_at,
        budget_ms,
        reserve,
        Some(cache_deadline),
        Some(cache_deadline),
        Some(later_cleanup_deadline),
    );
    assert_eq!(split.discovery, cache_deadline);
    assert_eq!(split.removal, cache_deadline);
    assert_eq!(split.checkout_cleanup, later_cleanup_deadline);
}

#[cfg(unix)]
#[test]
fn expired_cache_deadlines_still_dispatch_checkout_cleanup() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(&root, &["add", ".gitignore", "README.md"]);
    git(&root, &["commit", "-qm", "fixture"]);
    git(&root, &["remote", "add", "origin", "."]);
    git(
        &root,
        &["fetch", "-q", "origin", "main:refs/remotes/origin/main"],
    );
    git(&root, &["remote", "set-head", "origin", "main"]);

    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[cleanup]\nauto_remove = true\n",
    )
    .unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nclosed_worktrees_days = 1\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n",
    )
    .unwrap();

    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    let cache_owner = broker
        .start_worktree("unrepresented cache owner", None)
        .unwrap();
    let cache_owner_worktree = PathBuf::from(&cache_owner.worktree_path);
    std::fs::write(cache_owner_worktree.join("unrepresented.txt"), "local\n").unwrap();
    git(&cache_owner_worktree, &["add", "unrepresented.txt"]);
    git(&cache_owner_worktree, &["commit", "-qm", "unrepresented"]);
    broker
        .close_abandoning_unpushed(cache_owner.id, "fixture cache owner")
        .unwrap();
    assert!(
        broker
            .store()
            .active_leases()
            .unwrap()
            .iter()
            .all(|lease| lease.session_id != cache_owner.id),
        "the closed fixture owner must not retain active leases"
    );

    let cache = cache_owner_worktree.join("target");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
    std::fs::write(cache.join("payload"), b"unreached cache backlog").unwrap();

    let disposable = broker
        .start_worktree("eligible closed checkout", None)
        .unwrap();
    let disposable_worktree = PathBuf::from(&disposable.worktree_path);
    broker.close(disposable.id).unwrap();

    let stale_open = broker
        .start_worktree("stale session retirement candidate", None)
        .unwrap();
    age_open_session_for_retirement(
        &mut broker,
        stale_open.id,
        Path::new(&stale_open.worktree_path),
    );

    let now = Instant::now();
    let cache_deadline = now - Duration::from_millis(1);
    let checkout_cleanup_deadline = now + Duration::from_secs(30);
    let policy = load_retention_policy(&root).unwrap();
    let (outcome, _) = broker
        .sweep_artifacts_autonomously_with_test_lane_deadlines(
            &policy,
            ArtifactSweepScope::Drain,
            cache_deadline,
            cache_deadline,
            checkout_cleanup_deadline,
        )
        .unwrap();

    assert!(!outcome.complete, "expired cache discovery is incomplete");
    assert_eq!(outcome.directories_reclaimed, 0);
    assert!(
        cache.join("payload").is_file(),
        "the cache lane stays stopped"
    );
    let cleanup = outcome
        .auto_cleanup
        .expect("the independent checkout lane still runs");
    assert_eq!(
        cleanup.sessions_retired, 1,
        "an expired cache deadline cannot consume the retirement tranche"
    );
    assert_eq!(
        broker.store().session(stale_open.id).unwrap().cleanup_state,
        crate::SessionCleanupState::Closed
    );
    assert!(cleanup.removed.iter().any(|removed| {
        removed.sessions.contains(&disposable.id)
            && removed.worktree == disposable_worktree.to_string_lossy().as_ref()
    }));
    assert!(
        !disposable_worktree.exists(),
        "the eligible clean checkout is removed"
    );
    assert!(
        cache_owner_worktree.join("unrepresented.txt").is_file(),
        "the owner with an unrepresented commit remains protected"
    );
    assert!(
        cache.join("payload").is_file(),
        "checkout cleanup does not consume the unscanned cache"
    );
}

/// Explicit reclaim commands keep the pressure-scaled policy budget.
#[test]
fn explicit_and_closed_session_sweeps_keep_the_pressure_scaled_budget() {
    for scope in [
        ArtifactSweepScope::Drain,
        ArtifactSweepScope::FinishDrain,
        ArtifactSweepScope::AutomaticContinuation,
        ArtifactSweepScope::ClosedSession(7),
    ] {
        assert_eq!(
            artifact_sweep_budget_ms(5_000, scope, SweepUrgency::Routine),
            5_000
        );
        assert_eq!(
            artifact_sweep_budget_ms(5_000, scope, SweepUrgency::Pressured),
            60_000
        );
    }
}

#[test]
fn low_space_configured_worktree_root_remains_a_bounded_pressure_sample() {
    let preferred = PathBuf::from("/configured/repository-key");
    let fallback = PathBuf::from("/host/worktrees/repository-key");
    let legacy = PathBuf::from("/repository/.aethyme/worktrees");
    let plan = crate::WorktreeRootPlan {
        schema_version: 1,
        repository_root: PathBuf::from("/repository"),
        repository_key: "repository-key".into(),
        preferred_root: Some(preferred.clone()),
        preferred_source: Some(crate::WorktreeRootSource::RepositoryConfig),
        root_container: Some(PathBuf::from("/configured")),
        legacy_fallback_root: legacy.clone(),
        preferred_outside_repository: true,
        host_state_fallback_root: Some(fallback.clone()),
        preferred_unavailable_reason: Some(
            "/configured has low free space (worktrees.min_free_bytes)".into(),
        ),
        storage_context_refusal: None,
    };

    let roots = artifact_sweep_worktree_roots_from_plan(&plan);
    assert_eq!(roots.len(), 3, "placement sampling stays bounded");
    assert!(roots.contains(&preferred));
    assert!(roots.contains(&fallback));
    assert!(roots.contains(&legacy));

    let mut unavailable_root = plan;
    unavailable_root.preferred_unavailable_reason = Some("configured volume is not mounted".into());
    assert!(
        !artifact_sweep_worktree_roots_from_plan(&unavailable_root)
            .contains(&PathBuf::from("/configured/repository-key")),
        "a missing or refused root must not be mistaken for an affected volume"
    );
}

#[test]
fn artifact_sweep_headroom_roots_cover_bounded_and_targeted_scopes() {
    let main_root = PathBuf::from("/repository");
    let bounded_worktree_roots = vec![PathBuf::from("/external/worktrees")];
    let session_worktree_roots = vec![PathBuf::from("/older/custom/session")];
    let preparation_cache_roots = vec![PathBuf::from("/external/cache")];
    let targeted_worktree_root = PathBuf::from("/targeted/closed/session");

    for scope in [
        ArtifactSweepScope::Inline,
        ArtifactSweepScope::Drain,
        ArtifactSweepScope::FinishDrain,
    ] {
        let roots = artifact_sweep_budget_roots_for_scope(
            scope,
            &main_root,
            &bounded_worktree_roots,
            &session_worktree_roots,
            &preparation_cache_roots,
            None,
        );
        assert!(roots.contains(&main_root), "{scope:?}");
        assert!(roots.contains(&bounded_worktree_roots[0]), "{scope:?}");
        assert!(roots.contains(&preparation_cache_roots[0]), "{scope:?}");
        assert!(
            !roots.contains(&session_worktree_roots[0]),
            "foreground scope {scope:?} must not enumerate every session root"
        );
    }

    let roots = artifact_sweep_budget_roots_for_scope(
        ArtifactSweepScope::ClosedSession(42),
        &main_root,
        &bounded_worktree_roots,
        &session_worktree_roots,
        &preparation_cache_roots,
        Some(&targeted_worktree_root),
    );
    assert_eq!(
        roots,
        BTreeSet::from([main_root.clone(), targeted_worktree_root.clone()]),
        "a close-triggered pass samples only its exact worktree and the main root"
    );

    let roots = artifact_sweep_budget_roots_for_scope(
        ArtifactSweepScope::AutomaticContinuation,
        &main_root,
        &bounded_worktree_roots,
        &session_worktree_roots,
        &preparation_cache_roots,
        None,
    );
    assert!(roots.contains(&session_worktree_roots[0]));
    assert!(roots.contains(&preparation_cache_roots[0]));
}

#[test]
fn proactive_sweep_headroom_uses_configured_threshold_but_keeps_gate_floor() {
    let gib = 1024u64 * 1024 * 1024;
    let configured = 16 * gib;
    let threshold = artifact_sweep_headroom_threshold(configured);
    assert_eq!(threshold, configured);
    assert_eq!(
        crate::disk_headroom::sweep_urgency_with_inodes(
            Some(12 * gib),
            threshold,
            Some(crate::disk_headroom::MIN_GATE_HEADROOM_INODES),
            crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
        ),
        SweepUrgency::Pressured,
        "the proactive threshold should accelerate cleanup before the 8 GiB gate floor"
    );
    assert_eq!(
        artifact_sweep_headroom_threshold(0),
        crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES
    );
}
