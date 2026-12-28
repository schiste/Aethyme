//! Which ignored content keeps a checkout, and what the report says about it.

use super::*;

#[cfg(unix)]
#[test]
fn bounded_ignored_listing_keeps_existing_whole_checkout_policy() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "Auto cleanup test"]);
    git(
        root,
        &["config", "user.email", "auto-cleanup@example.invalid"],
    );
    std::fs::write(
        root.join(".gitignore"),
        ".aethyme/\nopaque/\nprivate.sqlite\n",
    )
    .unwrap();
    git(root, &["add", ".gitignore"]);
    git(root, &["commit", "-qm", "ignore disposable output"]);
    touch(root, "opaque/nested/user-data.json");
    touch(root, ".aethyme/run/worker.json");

    let policy = AutoCleanupPolicy::default();
    let reason = ignored_content_reason(root, &policy).unwrap().unwrap();
    assert!(
        reason.contains("opaque") || reason.contains(".aethyme"),
        "{reason}"
    );
    assert!(root.join("opaque/nested/user-data.json").exists());
}

/// Git lists a directory holding only pattern-ignored files and each of
/// them: the directory is reported once and a sibling still is, while the
/// fingerprint of a remembered keep covers the nested paths.
#[test]
fn a_blocking_directory_is_not_reported_again_for_its_files() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
    touch(root, "logs/a.log");
    touch(root, "logs/deep/b.log");
    touch(root, "logs-standalone.log");

    let blockers = ignored_content_blockers(root, &AutoCleanupPolicy::default(), 16).unwrap();

    let ignored_blockers = blockers
        .into_iter()
        .map(|(path, _)| path)
        .collect::<Vec<_>>();
    let fingerprint = keep_memo_fingerprint(root, &ignored_blockers);
    for nested in ["logs/deep", "logs/deep/b.log"] {
        assert!(
            fingerprint
                .iter()
                .any(|part| part.starts_with(&format!("{nested}="))),
            "{nested}: {fingerprint:?}"
        );
    }
    let kept = AutoKeptCheckout {
        ignored_blockers,
        ..Default::default()
    };
    let reported = serde_json::to_value(&kept).unwrap();
    let mut reported =
        serde_json::from_value::<Vec<String>>(reported["ignored_blockers"].clone()).unwrap();
    reported.sort();
    assert_eq!(reported, ["logs-standalone.log", "logs/"]);
}

#[cfg(unix)]
#[test]
fn file_pattern_releases_and_protected_refusals_are_counted() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "Auto cleanup test"]);
    git(
        root,
        &["config", "user.email", "auto-cleanup@example.invalid"],
    );
    std::fs::write(root.join(".gitignore"), "reports/*\n!reports/README.md\n").unwrap();
    touch(root, "reports/README.md");
    git(root, &["add", ".gitignore", "reports/README.md"]);
    git(root, &["commit", "-qm", "ignore generated reports"]);
    touch(root, "reports/quality-1.json");
    let policy = AutoCleanupPolicy {
        regenerable: vec!["reports/*.json".into(), "reports/*.pem".into()],
        ..Default::default()
    };

    let recorder = crate::phase_telemetry::Recorder::default();
    {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        assert_eq!(
            ignored_content_blockers(root, &policy, 16).unwrap(),
            Vec::<(String, String)>::new()
        );
        touch(root, "reports/signing.pem");
        let blockers = ignored_content_blockers(root, &policy, 16).unwrap();
        assert_eq!(blockers.len(), 1, "{blockers:?}");
        assert_eq!(blockers[0].0, "reports/signing.pem");
        assert!(blockers[0].1.contains("protected name"), "{blockers:?}");
    }
    let (_, counts) = recorder.totals();
    assert_eq!(
        counts.get("cleanup_checkout_released_by_file_pattern"),
        Some(&1),
        "{counts:?}"
    );
    assert_eq!(
        counts.get("cleanup_regenerable_protected_refused"),
        Some(&1),
        "{counts:?}"
    );
}

/// Unknown ignored content (a cache no rule declares regenerable) keeps
/// the checkout on disk, landed or merged by pull request alike: closing
/// deletes nothing and the removal lane, which runs in the same pass,
/// keeps the checkout for it. It keeps the session open only when
/// `[cleanup] ignored_directory_sweep` is on, because that sweep deletes
/// the ignored directories of closed checkouts without classifying them.
#[cfg(unix)]
#[test]
fn unknown_ignored_content_keeps_the_checkout_and_the_session_only_under_the_sweep() {
    const SWEEP: &str = "[cleanup]\nignored_directory_sweep = true\n";
    // (case, cleanup config, merged pull request, closes)
    let cases = [
        ("landed", None, false, true),
        ("merged pull request", None, true, true),
        ("landed, sweep on", Some(SWEEP), false, false),
        ("merged pull request, sweep on", Some(SWEEP), true, false),
    ];
    for (case, cleanup, merged, closes) in cases {
        let (_owner, _storage, mut broker) = landed_lane_fixture(cleanup);
        let root = broker.main_root().to_path_buf();
        std::fs::write(root.join(".git/info/exclude"), "tool-cache/\n").unwrap();
        let (session, worktree) = landed_lane_session(
            &mut broker,
            "landed with a tool cache",
            Some(aethyme_testkit::MergeStyle::MergeCommit),
        );
        std::fs::create_dir_all(worktree.join("tool-cache")).unwrap();
        std::fs::write(worktree.join("tool-cache/entry.bin"), "cached\n").unwrap();
        if merged {
            record_merged_pull_request(&mut broker, session.id, 41);
        }
        quiet_with_gone_holder(&mut broker, &session, 30);

        let report = broker.auto_cleanup_now(None).unwrap().unwrap();

        let state = broker.store().session(session.id).unwrap().cleanup_state;
        assert_eq!(
            state != SessionCleanupState::Open,
            closes,
            "{case}: {state:?} {report:#?}"
        );
        if closes {
            // The removal lane may reach the newly closed checkout in a
            // later pass; it keeps it for the unknown cache.
            let text = std::fs::canonicalize(&worktree)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let mut report = report;
            let mut kept = None;
            for _ in 0..3 {
                kept = report
                    .kept
                    .iter()
                    .find(|kept| kept.worktree == text)
                    .cloned();
                if kept.is_some() {
                    break;
                }
                report = broker.auto_cleanup_now(None).unwrap().unwrap();
            }
            let kept =
                kept.unwrap_or_else(|| panic!("{case}: the removal lane keeps it: {report:#?}"));
            assert_eq!(kept.code, "ignored_content", "{case}: {kept:?}");
        }
        assert!(
            worktree.join("tool-cache/entry.bin").exists(),
            "{case}: the unknown cache is never deleted"
        );
    }
}

/// A closed landed checkout whose only leftover is a cache its tool
/// tagged is removed; the same cache holding a `.env` keeps its checkout,
/// reported as `ignored_content`.
#[cfg(unix)]
#[test]
fn a_closed_landed_checkout_holding_only_a_tagged_cache_is_removed() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let root = broker.main_root().to_path_buf();
    std::fs::write(root.join(".git/info/exclude"), "tool-cache/\n").unwrap();
    let (_tagged_session, tagged) = closed_landed_checkout(&mut broker, "tagged cache only");
    touch(&tagged, "tool-cache/objects/ab/cdef");
    std::fs::write(tagged.join("tool-cache/CACHEDIR.TAG"), CACHEDIR_TAG).unwrap();
    let (_guarded_session, guarded) =
        closed_landed_checkout(&mut broker, "tagged cache with a secret");
    touch(&guarded, "tool-cache/objects/ab/cdef");
    touch(&guarded, "tool-cache/.env");
    std::fs::write(guarded.join("tool-cache/CACHEDIR.TAG"), CACHEDIR_TAG).unwrap();
    let guarded_text = std::fs::canonicalize(&guarded)
        .unwrap()
        .to_string_lossy()
        .into_owned();

    let mut guarded_codes = Vec::new();
    for _ in 0..3 {
        let report = broker.auto_cleanup_now(None).unwrap().unwrap();
        guarded_codes.extend(
            report
                .kept
                .iter()
                .filter(|kept| kept.worktree == guarded_text)
                .map(|kept| kept.code.clone()),
        );
        if !tagged.exists() && !guarded_codes.is_empty() {
            break;
        }
    }
    assert!(!tagged.exists(), "the tagged cache alone does not keep it");
    assert!(guarded.join("tool-cache/.env").is_file());
    assert!(
        guarded_codes.iter().any(|code| code == "ignored_content"),
        "{guarded_codes:?}"
    );
}

/// An ignored directory nothing recognises keeps its closed checkout,
/// is named in the report with the line that would release it, is not
/// re-listed while nothing changes, and is released once configured.
#[cfg(unix)]
#[test]
fn an_unknown_ignored_directory_is_named_remembered_and_released_by_configuration() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let root = broker.main_root().to_path_buf();
    std::fs::write(root.join(".git/info/exclude"), "project-cache/\n").unwrap();
    let (_session, worktree) = closed_landed_checkout(&mut broker, "unknown ignored cache");
    touch(&worktree, "project-cache/quality/index.json");
    let text = std::fs::canonicalize(&worktree)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let kept_entry = |report: &AutoCleanupReport| {
        report
            .kept
            .iter()
            .find(|kept| kept.worktree == text)
            .cloned()
            .unwrap_or_else(|| panic!("{report:#?}"))
    };

    let first = broker.auto_cleanup_now(None).unwrap().unwrap();
    let kept = kept_entry(&first);
    assert_eq!(kept.code, "ignored_content", "{kept:?}");
    assert_eq!(kept.ignored_blockers, vec!["project-cache/".to_string()]);
    assert_eq!(
        first.blocked_by_ignored,
        vec![BlockedByIgnored {
            name: "project-cache/".into(),
            checkouts: 1,
            config_line: Some("[cleanup] regenerable = [\"project-cache\"]".into()),
            config_refusal: None,
        }]
    );
    assert_eq!(first.lanes.unwrap().removal_memo_skips, 0);
    let memo = broker.store().meta_get(KEEP_MEMO_KEY).unwrap();
    assert_eq!(
        blocked_by_ignored_from_meta(memo.as_deref()),
        first.blocked_by_ignored,
        "status reads the same aggregate"
    );

    // Unchanged: the remembered verdict is reused, still reported.
    let second = broker.auto_cleanup_now(None).unwrap().unwrap();
    assert_eq!(second.lanes.unwrap().removal_memo_skips, 1, "{second:#?}");
    assert_eq!(kept_entry(&second).ignored_blockers, kept.ignored_blockers);

    // A change inside the blocker re-proves the checkout.
    touch(&worktree, "project-cache/new-report.json");
    let third = broker.auto_cleanup_now(None).unwrap().unwrap();
    assert_eq!(third.lanes.unwrap().removal_memo_skips, 0, "{third:#?}");
    assert_eq!(kept_entry(&third).code, "ignored_content");
    assert!(worktree.join("project-cache/quality/index.json").is_file());

    // The repository declares it regenerable: the policy change alone
    // invalidates the remembered verdict and the checkout goes.
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[cleanup]\nregenerable = [\"project-cache\"]\n",
    )
    .unwrap();
    for _ in 0..2 {
        if !worktree.exists() {
            break;
        }
        broker.auto_cleanup_now(None).unwrap().unwrap();
    }
    assert!(
        !worktree.exists(),
        "the configured cache no longer keeps it"
    );
}

#[cfg(unix)]
#[test]
fn a_standalone_ignored_file_is_named_with_its_line_and_released_by_a_file_pattern() {
    let (_owner, _storage, mut broker) = landed_lane_fixture(None);
    let root = broker.main_root().to_path_buf();
    std::fs::write(root.join(".git/info/exclude"), "quality-*.json\n").unwrap();
    let (_session, worktree) = closed_landed_checkout(&mut broker, "generated report file");
    touch(&worktree, "quality-report.json");
    // A link the same pattern names is unlinked; its target is not touched.
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("kept.json"), "outside\n").unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("kept.json"),
        worktree.join("quality-link.json"),
    )
    .unwrap();
    let text = std::fs::canonicalize(&worktree)
        .unwrap()
        .to_string_lossy()
        .into_owned();

    let first = broker.auto_cleanup_now(None).unwrap().unwrap();
    let kept = first
        .kept
        .iter()
        .find(|kept| kept.worktree == text)
        .cloned()
        .unwrap_or_else(|| panic!("{first:#?}"));
    assert_eq!(kept.code, "ignored_content", "{kept:?}");
    assert!(
        kept.ignored_blockers
            .contains(&"quality-report.json".to_string()),
        "{kept:?}"
    );
    let report_row = first
        .blocked_by_ignored
        .iter()
        .find(|row| row.name == "quality-report.json")
        .cloned()
        .unwrap_or_else(|| panic!("{first:#?}"));
    assert_eq!(
        report_row,
        BlockedByIgnored {
            name: "quality-report.json".into(),
            checkouts: 1,
            config_line: Some("[cleanup] regenerable = [\"quality-report.json\"]".into()),
            config_refusal: None,
        }
    );

    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[cleanup]\nregenerable = [\"quality-*.json\"]\n",
    )
    .unwrap();
    for _ in 0..2 {
        if !worktree.exists() {
            break;
        }
        broker.auto_cleanup_now(None).unwrap().unwrap();
    }
    assert!(
        !worktree.exists(),
        "the file pattern no longer keeps the checkout"
    );
    assert!(outside.path().join("kept.json").is_file());
}
