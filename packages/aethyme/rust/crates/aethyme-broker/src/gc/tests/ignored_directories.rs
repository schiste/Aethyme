//! Reclaiming ignored directories of closed checkouts.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn opted_in_sweep_reclaims_opaque_ignored_roots_but_keeps_files_and_checkout_grace() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, cache) = closed_artifact_cache(&mut broker, "ignored data");
    let (ignored_directory, standalone_file) = unknown_ignored_directory(&worktree);
    let protected_record = worktree.join(".aethyme/qualification/manifest.json");
    std::fs::create_dir_all(protected_record.parent().unwrap()).unwrap();
    std::fs::write(&protected_record, b"broker-owned qualification record").unwrap();
    enable_closed_artifact_sweep(&root);
    enable_ignored_directory_sweep(&root);
    set_closed_worktree_grace(&root, 360);

    let (complete, removed) = run_closed_artifact_sweep(&mut broker, &root, session_id);

    assert!(complete);
    assert!(removed > 0);
    assert!(
        !ignored_directory.exists(),
        "the opt-in ignored folder is disposable"
    );
    assert!(
        !cache.exists(),
        "the existing artifact catalog still applies"
    );
    assert_eq!(
        std::fs::read(&standalone_file).unwrap(),
        b"standalone ignored file"
    );
    assert_eq!(
        std::fs::read(&protected_record).unwrap(),
        b"broker-owned qualification record",
        "broker qualification metadata remains protected even when Git ignores its parent"
    );
    assert!(worktree.is_dir(), "artifact cleanup preserves the checkout");
    assert_eq!(
        broker.store().session(session_id).unwrap().status,
        crate::SessionStatus::Closed
    );
    assert_eq!(
        load_retention_policy(&root)
            .unwrap()
            .closed_worktree_grace_hours,
        360
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn ignored_directory_sweep_is_off_by_default_and_strict_mode_keeps_it_off() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, cache) = closed_artifact_cache(&mut broker, "opt in required");
    let (ignored_directory, standalone_file) = unknown_ignored_directory(&worktree);
    enable_closed_artifact_sweep(&root);

    assert!(
        !crate::AutoCleanupPolicy::load(&root)
            .unwrap()
            .ignored_directory_sweep
    );
    let (_, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);
    assert!(ignored_directory.is_dir());
    assert!(standalone_file.is_file());
    assert!(!cache.exists());

    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[cleanup]\nauto_remove = false\nstrict = true\nignored_directory_sweep = true\n",
    )
    .unwrap();
    let (complete, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);
    assert!(!complete, "strict mode pauses unattended artifact cleanup");
    assert!(ignored_directory.is_dir());
    assert!(standalone_file.is_file());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn ignored_directory_recovery_queue_is_typed_and_legacy_paths_stay_catalog_only() {
    let path = std::env::temp_dir()
        .join("closed-checkout/ignored-data")
        .to_string_lossy()
        .into_owned();
    let encoded = encode_interrupted_ignored_directories(std::slice::from_ref(&path)).unwrap();

    assert_eq!(
        decode_interrupted_ignored_directories(Some(&encoded)).unwrap(),
        vec![path.clone()]
    );
    assert_eq!(
        decode_interrupted_paths(Some(&path)).unwrap(),
        vec![path.clone()]
    );
    assert!(decode_interrupted_ignored_directories(Some(&path)).is_err());
    assert!(decode_interrupted_ignored_directories(Some(
        r#"{"version":2,"paths":[{"kind":"ignored_directory_root","path":"/tmp/closed-checkout/ignored-data"}]}"#
    ))
    .is_err());
    assert!(decode_interrupted_ignored_directories(Some(
        r#"{"version":1,"paths":[{"kind":"future_kind","path":"/tmp/closed-checkout/ignored-data"}]}"#
    ))
    .is_err());
    assert!(decode_interrupted_ignored_directories(Some(
        r#"{"version":1,"paths":[{"kind":"ignored_directory_root","path":"relative/ignored-data"}]}"#
    ))
    .is_err());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn ignored_directory_policy_drift_after_plan_blocks_before_unlink() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, _) = closed_artifact_cache(&mut broker, "policy drift");
    let (ignored_directory, _) = unknown_ignored_directory(&worktree);
    enable_closed_artifact_sweep(&root);
    enable_ignored_directory_sweep(&root);

    let _change_policy_after_plan = ArtifactSweepTestMutationInterrupt::rewrite_file_before_removal(
        &ignored_directory,
        &root.join(".aethyme/config.toml"),
        "[cleanup]\nauto_remove = false\nstrict = true\nignored_directory_sweep = true\n",
    );
    let (complete, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);

    assert!(!complete);
    assert!(ignored_directory.is_dir());
    assert!(ignored_directory.join("unique-dataset.sqlite").is_file());
    assert_eq!(
        decode_interrupted_ignored_directories(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY)
                .unwrap()
                .as_deref()
        )
        .unwrap(),
        vec![ignored_directory.to_string_lossy().into_owned()],
        "the typed resume witness is retained after policy drift"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn ignored_directory_status_drift_after_plan_blocks_before_unlink() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, _) = closed_artifact_cache(&mut broker, "ignore drift");
    let (ignored_directory, _) = unknown_ignored_directory(&worktree);
    enable_closed_artifact_sweep(&root);
    enable_ignored_directory_sweep(&root);

    let _remove_ignore_after_plan = ArtifactSweepTestMutationInterrupt::rewrite_file_before_removal(
        &ignored_directory,
        &worktree.join(".gitignore"),
        "/.aethyme/\n/target/\n/ignored-root.txt\n",
    );
    let (complete, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);

    assert!(!complete);
    assert!(ignored_directory.is_dir());
    assert!(ignored_directory.join("unique-dataset.sqlite").is_file());
    assert_eq!(
        decode_interrupted_ignored_directories(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY)
                .unwrap()
                .as_deref()
        )
        .unwrap(),
        vec![ignored_directory.to_string_lossy().into_owned()]
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn ignored_directory_partial_removal_waits_for_opt_in_before_resuming() {
    let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, cache) = closed_artifact_cache(&mut broker, "partial ignored data");
    std::fs::remove_dir_all(cache).unwrap();
    let ignored_directory = worktree.join("ignored-data");
    std::fs::create_dir_all(&ignored_directory).unwrap();
    std::fs::write(ignored_directory.join("first"), b"first").unwrap();
    std::fs::write(ignored_directory.join("second"), b"second").unwrap();
    enable_closed_artifact_sweep(&root);
    enable_ignored_directory_sweep(&root);

    let _interrupt_after_first_unlink =
        ArtifactSweepTestMutationInterrupt::after_first_unlink(&ignored_directory);
    let (partial, removed) = run_closed_artifact_sweep(&mut broker, &root, session_id);
    assert!(!partial);
    assert_eq!(removed, 0, "a partially removed directory is not reclaimed");
    assert!(ignored_directory.is_dir());
    assert_eq!(
        std::fs::read_dir(&ignored_directory).unwrap().count(),
        1,
        "exactly one payload was removed before interruption"
    );
    let typed_queue = broker
        .artifact_sweep_meta_get(ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY)
        .unwrap()
        .expect("partial generic removal persists its typed path witness");
    assert_eq!(
        decode_interrupted_ignored_directories(Some(&typed_queue)).unwrap(),
        vec![ignored_directory.to_string_lossy().into_owned()]
    );
    drop(_interrupt_after_first_unlink);

    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[cleanup]\nauto_remove = false\nstrict = false\nignored_directory_sweep = false\n",
    )
    .unwrap();
    let (disabled_complete, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);
    assert!(!disabled_complete);
    assert!(ignored_directory.is_dir());
    assert_eq!(
        broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY)
            .unwrap()
            .as_deref(),
        Some(typed_queue.as_str()),
        "opt-out does not weaken the persisted witness or continue deletion"
    );

    enable_ignored_directory_sweep(&root);
    let (complete, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);
    assert!(complete);
    assert!(!ignored_directory.exists());
    assert!(
        decode_interrupted_ignored_directories(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY)
                .unwrap()
                .as_deref()
        )
        .unwrap()
        .is_empty()
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn ignored_directory_replacement_with_symlink_is_retained() {
    let (temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, _) = closed_artifact_cache(&mut broker, "symlink replacement");
    let (ignored_directory, _) = unknown_ignored_directory(&worktree);
    let moved_directory = temporary.path().join("moved-ignored-directory");
    let replacement = temporary.path().join("replacement-target");
    std::fs::create_dir(&replacement).unwrap();
    std::fs::write(replacement.join("keep"), b"outside target").unwrap();
    enable_closed_artifact_sweep(&root);
    enable_ignored_directory_sweep(&root);

    let _replace_after_plan = ArtifactSweepTestMutationInterrupt::replace_directory_with_symlink(
        &ignored_directory,
        &ignored_directory,
        &moved_directory,
        &replacement,
    );
    let (complete, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);

    assert!(!complete);
    assert!(ignored_directory.is_symlink());
    assert!(moved_directory.join("unique-dataset.sqlite").is_file());
    assert_eq!(
        std::fs::read(replacement.join("keep")).unwrap(),
        b"outside target"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn replaced_checkout_root_after_plan_is_retained() {
    let (temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, _) = closed_artifact_cache(&mut broker, "checkout root drift");
    let (ignored_directory, _) = unknown_ignored_directory(&worktree);
    let moved_checkout = temporary.path().join("moved-checkout-root");
    let replacement = temporary.path().join("replacement-checkout-root");
    std::fs::create_dir(&replacement).unwrap();
    std::fs::create_dir(replacement.join("ignored-data")).unwrap();
    std::fs::write(
        replacement.join("ignored-data/keep"),
        b"replacement checkout contents",
    )
    .unwrap();
    enable_closed_artifact_sweep(&root);
    enable_ignored_directory_sweep(&root);

    let _replace_checkout_after_plan =
        ArtifactSweepTestMutationInterrupt::replace_directory_with_symlink(
            &ignored_directory,
            &worktree,
            &moved_checkout,
            &replacement,
        );
    let (complete, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);

    assert!(!complete);
    assert!(worktree.is_symlink());
    assert!(
        moved_checkout
            .join("ignored-data/unique-dataset.sqlite")
            .is_file()
    );
    assert_eq!(
        std::fs::read(replacement.join("ignored-data/keep")).unwrap(),
        b"replacement checkout contents"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn live_checkout_alias_blocks_ignored_directory_reclamation() {
    use std::os::unix::fs::symlink;

    let (temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session_id, worktree, _) = closed_artifact_cache(&mut broker, "live alias");
    let (ignored_directory, _) = unknown_ignored_directory(&worktree);
    let live_alias = temporary.path().join("live-checkout-alias");
    symlink(&worktree, &live_alias).unwrap();
    broker
        .store()
        .register_session(&crate::types::NewSession {
            worktree_path: live_alias.to_string_lossy().into_owned(),
            branch: "live-checkout-alias".into(),
            origin: crate::types::SessionOrigin::Adopted,
            task: Some("live checkout alias blocker".into()),
            diff_base: None,
            adoption_base: None,
            adopted_head: None,
            repository_contract: None,
            pid: None,
            command: None,
            log_path: None,
            agent_identity: None,
        })
        .unwrap();
    enable_closed_artifact_sweep(&root);
    enable_ignored_directory_sweep(&root);

    let (complete, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);

    assert!(!complete);
    assert!(ignored_directory.is_dir());
    assert!(ignored_directory.join("unique-dataset.sqlite").is_file());
}

#[test]
fn ignored_directory_policy_honors_keep_globs() {
    let policy = crate::AutoCleanupPolicy {
        ignored_directory_sweep: true,
        keep: vec!["*-pinned".into()],
        ..Default::default()
    };

    assert!(!ignored_directory_sweep_policy_allows_checkout(
        &policy,
        Path::new("/worktrees/agent-pinned")
    ));
    assert!(ignored_directory_sweep_policy_allows_checkout(
        &policy,
        Path::new("/worktrees/agent-disposable")
    ));
}
