//! Stripping rebuildable directories from closed checkouts.

use super::*;

/// Regenerable directories leave a closed checkout by rename, top-level
/// and nested, while tracked and unignored content stays; the entries
/// are recorded as stripped (never as the checkout itself) and the
/// deleter removes them and counts their bytes.
#[test]
fn a_closed_checkout_is_stripped_of_regenerable_directories() {
    let (owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed_with_dependencies(&mut broker, "strip");

    let report = strip_pass(&broker);

    assert_eq!(report.directories_stripped, 2, "{report:#?}");
    assert_eq!(report.checkouts_stripped, 1, "{report:#?}");
    assert!(!worktree.join("node_modules").exists());
    assert!(!worktree.join("packages/app/node_modules").exists());
    assert!(worktree.join("packages/app").is_dir());
    assert!(
        worktree.join("vendor/keep.js").exists(),
        "unignored content stays"
    );
    assert!(worktree.join("base.txt").exists(), "tracked content stays");
    let rows = broker.checkout_trash_rows();
    let stripped = rows
        .values()
        .flat_map(|entries| entries.values())
        .filter(|row| row.session_id == session.id && row.stripped && !row.pending)
        .count();
    assert_eq!(stripped, 2, "{rows:?}");
    assert!(
        !broker.checkout_retirement_owns(session.id),
        "a stripped directory never stands for the checkout"
    );
    for dir in rows.keys() {
        assert!(
            !dir.starts_with(&worktree),
            "the trash is outside the checkout"
        );
    }
    let lock = owner.path().join(crate::checkout_trash::DELETER_LOCK_FILE);
    let drained = broker
        .drain_checkout_trash_with_lock(Some(&lock), Instant::now() + Duration::from_secs(600));
    assert_eq!(drained.stripped_entries_removed, 2, "{drained:?}");
    // Bytes are the volume's free-space change across each removal (no
    // per-file stat), which other writers on a shared test volume can
    // hide for a tree this small, so the unlinks are checked instead.
    assert!(drained.unlinks >= 8, "{drained:?}");
    // The pass remembers the checkout and does not list it again.
    let again = strip_pass(&broker);
    assert_eq!(again.checkouts_examined, 0, "{again:#?}");
}

/// An open session's checkout is never stripped, nor a closed one a
/// process still uses.
#[test]
fn open_or_used_checkouts_are_never_stripped() {
    let (_owner, _storage, mut broker) = fixture();
    exclude_node_modules(&broker);
    let open = broker.start_worktree("still open", None).unwrap();
    let open_worktree = PathBuf::from(&open.worktree_path);
    std::fs::create_dir_all(open_worktree.join("node_modules/dep")).unwrap();
    std::fs::write(open_worktree.join("node_modules/dep/index.js"), "x\n").unwrap();
    let (_used, used_worktree) = closed_with_dependencies(&mut broker, "in use");
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
            pid: std::process::id(),
            command: "node".into(),
            descriptor: "cwd".into(),
            file_type: Some("DIR".into()),
            path: std::fs::canonicalize(&used_worktree).unwrap(),
        }]),
    ));

    let report = strip_pass(&broker);

    assert_eq!(report.directories_stripped, 0, "{report:#?}");
    assert_eq!(
        report.refused.get("process_using_checkout"),
        Some(&1),
        "{report:#?}"
    );
    assert!(open_worktree.join("node_modules/dep/index.js").exists());
    assert!(
        used_worktree
            .join("node_modules/left-pad/index.js")
            .exists()
    );
}

/// A sandboxed run strips nothing and examines nothing for it: every
/// judgement would need the process table it cannot read. The backlogs
/// the last unsandboxed pass recorded stand.
#[test]
fn a_sandboxed_run_leaves_stripping_to_an_unsandboxed_pass() {
    let (_owner, _storage, mut broker) = fixture();
    exclude_node_modules(&broker);
    let (_session, worktree) = closed(&mut broker, "sandboxed strip", |_| {});
    std::fs::create_dir_all(worktree.join("node_modules/dep")).unwrap();
    std::fs::write(worktree.join("node_modules/dep/index.js"), "x\n").unwrap();
    std::fs::write(
        worktree.join("node_modules/.modules.yaml"),
        "layoutVersion: 5\n",
    )
    .unwrap();
    broker
        .store_ref()
        .meta_set(crate::broker::strip_idle::IDLE_STRIP_BACKLOG_KEY, "7")
        .unwrap();

    let report = {
        let _sandboxed = crate::sandbox_context::SandboxedOverride::set(true);
        run(&mut broker)
    };

    assert_eq!(report.strip.checkouts_examined, 0, "{report:#?}");
    assert_eq!(report.strip.directories_stripped, 0, "{report:#?}");
    assert_eq!(report.idle_strip.strip.checkouts_examined, 0, "{report:#?}");
    assert!(worktree.join("node_modules/dep/index.js").exists());
    assert_eq!(broker.checkout_strip_progress().idle_backlog, 7);
    assert!(broker.checkout_retirement_sandboxed_at_ms().is_some());
}

/// The retirement run strips first, then judges the small tree that is
/// left: the checkout retires clean in the same run.
#[test]
fn a_run_strips_then_retires_the_remainder() {
    let (_owner, _storage, mut broker) = fixture();
    exclude_node_modules(&broker);
    let (session, worktree) = closed(&mut broker, "strip then retire", |_| {});
    std::fs::create_dir_all(worktree.join("node_modules/dep")).unwrap();
    std::fs::write(worktree.join("node_modules/dep/index.js"), "x\n").unwrap();
    std::fs::write(
        worktree.join("node_modules/.modules.yaml"),
        "layoutVersion: 5\n",
    )
    .unwrap();

    let report = run(&mut broker);

    assert!(!report.closed_lap_first, "a small backlog strips first");
    assert_eq!(report.strip.directories_stripped, 1, "{report:#?}");
    assert_eq!(report.retired_clean, 1, "{report:#?}");
    assert!(retired_away(&worktree));
    assert!(is_cleaned(&broker, session.id));
    let progress = broker.checkout_strip_progress();
    assert_eq!(progress.last_directories_stripped, 1, "{progress:#?}");
    assert!(progress.backlog.observed_at_ms > 0, "{progress:#?}");
}

/// `finish` strips the closed checkout through the same rules.
#[test]
fn finish_strips_a_closed_checkout() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed_with_dependencies(&mut broker, "finish strip");

    let stripped = broker.strip_checkout_at_finish(session.id).unwrap();

    assert_eq!(stripped, 2);
    assert!(!worktree.join("node_modules").exists());
    assert!(worktree.join("vendor/keep.js").exists());
}

/// One `git worktree list` serves every lookup of a run.
#[test]
fn a_run_lists_worktrees_once() {
    let (_owner, _storage, broker) = fixture();
    let repo = broker.repo_handle();
    let scope = crate::git::WorktreeInventoryRunScope::enter();
    let first = repo.worktree_inventory_for_run().unwrap();
    let root = broker.main_root().to_path_buf();
    git(&root, &["worktree", "add", "-q", "-b", "later", "../later"]);
    let second = repo.worktree_inventory_for_run().unwrap();
    assert_eq!(first, second, "the run reuses its listing");
    drop(scope);
    assert_eq!(repo.worktree_inventory().unwrap().len(), first.len() + 1);
    assert_eq!(
        repo.worktree_inventory_for_run().unwrap().len(),
        first.len() + 1,
        "outside a run scope nothing is cached"
    );
}

/// The strip spends its budget on folders that exist: thousands of
/// recorded sessions whose folders are gone (and closed earlier) cost
/// one pool listing, and the backlog is counted only after every
/// checkout was stripped, so counting never eats the stripping budget
/// (on the busiest repository the count took 7 to 65 s and ran first,
/// and no pass ever reached a checkout).
#[test]
fn the_strip_starts_from_existing_folders_and_counts_the_backlog_last() {
    let (_owner, _storage, mut broker) = fixture();
    let mut worktrees = Vec::new();
    for index in 0..5 {
        let (_session, worktree) =
            closed_with_dependencies(&mut broker, &format!("pool member {index}"));
        worktrees.push(worktree);
    }
    let pool = worktrees[0]
        .parent()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    broker
        .store()
        .connection()
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000)
                 INSERT INTO sessions (worktree_path, branch, origin, status, created_at,
                    updated_at, last_activity_at, cleanup_state, closed_at, cleanup_completed_at)
                 SELECT ?1 || '/gone-' || i, 'agent/gone-' || i, 'spawned', 'cleaned', 1000,
                    1000, 1000, 'cleaned', 1000 + i, 1000 + i FROM n",
            rusqlite::params![pool],
        )
        .unwrap();
    let seen = std::rc::Rc::new(std::cell::RefCell::new(None));
    let hook_seen = seen.clone();
    let hook_worktrees = worktrees.clone();
    crate::broker::strip::set_before_backlog_hook(Some(Box::new(move || {
        *hook_seen.borrow_mut() = Some(
            hook_worktrees
                .iter()
                .filter(|worktree| worktree.join("node_modules").exists())
                .count(),
        );
    })));

    let report = strip_pass(&broker);
    crate::broker::strip::set_before_backlog_hook(None);

    assert_eq!(
        *seen.borrow(),
        Some(0),
        "every checkout was stripped before the backlog count began"
    );
    assert_eq!(report.folders_found, 5, "{report:#?}");
    assert_eq!(report.checkouts_examined, 5, "{report:#?}");
    assert_eq!(report.checkouts_stripped, 5, "{report:#?}");
    assert_eq!(report.directories_stripped, 10, "{report:#?}");
    assert_eq!(report.backlog.closed_folders, 5, "{report:#?}");
    assert!(!report.more_remaining, "{report:#?}");
}

/// A sub-project's virtual environment (`backend/.venv`) is found and
/// stripped with its witness, a marker file the repository declared
/// under `[cleanup] venv_markers` included. An undeclared dotfile keeps
/// its environment, and so does `.env` whatever is declared; the names
/// (only the names) are reported for `broker status`.
#[test]
fn a_nested_sub_project_venv_is_stripped_with_its_witness() {
    let (_owner, _storage, mut broker) = fixture();
    let info = broker.main_root().join(".git/info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("exclude"), ".venv/\n").unwrap();
    std::fs::write(
        broker.main_root().join(".aethyme/config.toml"),
        "[cleanup]\nvenv_markers = [\".env-check.json\"]\n",
    )
    .unwrap();
    let (_session, worktree) = closed(&mut broker, "nested venv", |_| {});
    for project in ["backend", "worker", "api"] {
        let venv = worktree.join(project).join(".venv");
        std::fs::create_dir_all(venv.join("lib/python3.12/site-packages/dep")).unwrap();
        std::fs::create_dir_all(venv.join("bin")).unwrap();
        std::fs::write(venv.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        std::fs::write(venv.join(".gitignore"), "*\n").unwrap();
        std::fs::write(venv.join(".env-check.json"), "{}\n").unwrap();
    }
    std::fs::write(worktree.join("worker/.venv/.tool-state"), "x\n").unwrap();
    std::fs::write(worktree.join("api/.venv/.env"), "TOKEN=secret\n").unwrap();

    let report = strip_pass(&broker);

    assert_eq!(report.candidates_found, 3, "{report:#?}");
    assert_eq!(report.directories_stripped, 1, "{report:#?}");
    assert_eq!(
        report.refused.get("unexpected_content"),
        Some(&2),
        "{report:#?}"
    );
    assert!(!worktree.join("backend/.venv").exists());
    assert!(worktree.join("backend").is_dir());
    assert!(worktree.join("worker/.venv/.tool-state").exists());
    assert!(worktree.join("api/.venv/.env").exists());
    assert_eq!(
        report.venv_unexpected.iter().cloned().collect::<Vec<_>>(),
        [".env", ".tool-state"],
        "{report:#?}"
    );
    let progress = broker.next_checkout_strip_progress(
        &crate::broker::strip::CheckoutStripProgress::default(),
        &CheckoutRetirementReport {
            strip: report.clone(),
            ..CheckoutRetirementReport::default()
        },
    );
    assert_eq!(
        progress.venv_unexpected.keys().cloned().collect::<Vec<_>>(),
        [".env", ".tool-state"]
    );
}

/// A behind, locally edited primary checkout (its config lacks the
/// marker) while the default branch's tip declares it: a real strip of
/// a closed checkout removes the venv holding the marker file. A strip
/// that ran before the tip declared it (and so remembered the checkout
/// as handled) judges the checkout again once the declaration lands.
#[test]
fn a_marker_declared_only_on_the_integration_tip_strips_the_venv() {
    let (_owner, _storage, mut broker) = fixture();
    let root = broker.main_root().to_path_buf();
    let base = git(&root, &["rev-parse", "HEAD"]).trim().to_string();
    let local = "[cleanup]\nstrict = false\n";
    let publish_tip = |config: &str| {
        std::fs::write(root.join(".aethyme/config.toml"), config).unwrap();
        git(&root, &["add", "-f", ".aethyme/config.toml"]);
        git(&root, &["commit", "-qm", "tip"]);
        git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(&root, &["reset", "-q", "--hard", &base]);
        std::fs::write(root.join(".aethyme/config.toml"), local).unwrap();
    };
    let info = root.join(".git/info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("exclude"), ".venv/\n").unwrap();
    let (_session, worktree) = closed(&mut broker, "tip marker", |_| {});
    publish_tip(local);
    let venv = worktree.join("backend/.venv");
    std::fs::create_dir_all(venv.join("lib/python3.12/site-packages/dep")).unwrap();
    std::fs::write(venv.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    std::fs::write(venv.join(".env-check.json"), "{}\n").unwrap();

    let before = strip_pass(&broker);
    assert_eq!(before.directories_stripped, 0, "{before:#?}");
    assert!(venv.exists());

    publish_tip("[cleanup]\nvenv_markers = [\".env-check.json\"]\n");
    assert_eq!(
        aethyme_config::read_config_toml(&root.join(".aethyme"), "config")
            .unwrap()
            .unwrap()
            .1,
        local
    );
    let after = strip_pass(&broker);
    assert_eq!(after.directories_stripped, 1, "{after:#?}");
    assert!(!venv.exists());
    assert!(worktree.join("backend").is_dir());
}

/// The strip memo records the marker set it was written under. A failed
/// tip read or a removed declaration only shrinks the set and leaves
/// the memo alone (and is never recorded); a gained marker sends
/// remembered checkouts back to be judged.
#[test]
fn the_strip_memo_resets_only_when_a_marker_is_gained() {
    let (_owner, _storage, mut broker) = fixture();
    let root = broker.main_root().to_path_buf();
    let base = git(&root, &["rev-parse", "HEAD"]).trim().to_string();
    let local = "[cleanup]\nstrict = false\n";
    let publish_tip = |config: &str| {
        std::fs::write(root.join(".aethyme/config.toml"), config).unwrap();
        git(&root, &["add", "-f", ".aethyme/config.toml"]);
        git(&root, &["commit", "-qm", "tip"]);
        git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(&root, &["reset", "-q", "--hard", &base]);
        std::fs::write(root.join(".aethyme/config.toml"), local).unwrap();
    };
    let tip_with = |name: &str| format!("[cleanup]\nvenv_markers = [\"{name}\"]\n");
    let info = root.join(".git/info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("exclude"), ".venv/\n").unwrap();
    let (_session, worktree) = closed(&mut broker, "memo markers", |_| {});
    let venv = worktree.join("backend/.venv");
    std::fs::create_dir_all(venv.join("lib")).unwrap();
    std::fs::write(venv.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    std::fs::write(venv.join(".env-check.json"), "{}\n").unwrap();
    let recorded = |broker: &crate::Broker| {
        broker.meta_json::<Vec<String>>(crate::broker::strip::CHECKOUT_STRIP_MARKERS_KEY)
    };

    publish_tip(&tip_with(".env-check.json"));
    let first = strip_pass(&broker);
    assert_eq!(first.directories_stripped, 1, "{first:#?}");
    assert_eq!(recorded(&broker), [".env-check.json"]);

    // A failed tip read (origin/HEAD pointing outside origin/ is a Git
    // error): the set shrinks, the memo is kept and not rewritten.
    git(
        &root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/heads/main",
        ],
    );
    let recorder = crate::phase_telemetry::Recorder::default();
    let failed = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        strip_pass(&broker)
    };
    assert_eq!(failed.skipped_remembered, 1, "{failed:#?}");
    assert_eq!(recorded(&broker), [".env-check.json"]);
    assert_eq!(
        recorder
            .totals()
            .1
            .get("checkout_strip_venv_markers_tip_read_failed"),
        Some(&1)
    );

    // A marker gained locally while the tip is unreadable is judged
    // again, but the incomplete set is not recorded.
    std::fs::write(root.join(".aethyme/config.toml"), tip_with(".local-marker")).unwrap();
    let local_gain = strip_pass(&broker);
    assert_eq!(local_gain.skipped_remembered, 0, "{local_gain:#?}");
    assert_eq!(recorded(&broker), [".env-check.json"]);

    // The declaration removed on a readable tip: still kept, not stored.
    git(
        &root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    publish_tip(local);
    let removed = strip_pass(&broker);
    assert_eq!(removed.skipped_remembered, 1, "{removed:#?}");
    assert_eq!(recorded(&broker), [".env-check.json"]);

    // A marker gained: the checkout is judged again and the set stored.
    publish_tip(&tip_with(".other-marker"));
    let gained = strip_pass(&broker);
    assert_eq!(gained.skipped_remembered, 0, "{gained:#?}");
    assert_eq!(recorded(&broker), [".other-marker"]);
}

/// A checkout kept only for a transient reason (here every Git probe
/// fails) is backed off: the next pass skips it without counting it
/// toward the cap, so a newer checkout is still stripped; once the
/// backoff has passed and the probe works, it is stripped and the
/// backoff cleared.
#[test]
fn a_transient_keep_backs_off_without_using_the_cap() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed_with_dependencies(&mut broker, "probe fails");
    crate::broker::strip::set_probes_fail_for_tests(true);
    let far = Instant::now() + Duration::from_secs(600);
    let pass = |broker: &crate::Broker, cap: usize| {
        let mut run = broker
            .begin_checkout_retirement_run(far)
            .unwrap()
            .expect("open paths resolve");
        broker.strip_closed_checkouts(&mut run, far, cap)
    };

    let first = pass(&broker, 1);

    assert_eq!(first.refused.get("probe_failed"), Some(&2), "{first:#?}");
    assert_eq!(first.backoff_set, 1, "{first:#?}");
    let backoff: std::collections::BTreeMap<i64, crate::broker::strip::StripBackoff> =
        broker.meta_json(crate::broker::strip::CHECKOUT_STRIP_BACKOFF_KEY);
    assert_eq!(backoff[&session.id].failures, 1, "{backoff:?}");

    crate::broker::strip::set_probes_fail_for_tests(false);
    let (_newer, newer_worktree) = closed_with_dependencies(&mut broker, "newer");
    let second = pass(&broker, 1);

    assert_eq!(second.skipped_backoff, 1, "{second:#?}");
    assert_eq!(second.checkouts_stripped, 1, "{second:#?}");
    assert!(!newer_worktree.join("node_modules").exists());
    assert!(worktree.join("node_modules").exists());

    broker
        .update_meta_json(
            crate::broker::strip::CHECKOUT_STRIP_BACKOFF_KEY,
            |stored: &mut std::collections::BTreeMap<i64, crate::broker::strip::StripBackoff>| {
                for entry in stored.values_mut() {
                    entry.until_ms = 0;
                }
            },
        )
        .unwrap();
    let third = pass(&broker, 1);

    assert_eq!(third.checkouts_stripped, 1, "{third:#?}");
    assert!(!worktree.join("node_modules").exists());
    let backoff: std::collections::BTreeMap<i64, crate::broker::strip::StripBackoff> =
        broker.meta_json(crate::broker::strip::CHECKOUT_STRIP_BACKOFF_KEY);
    assert!(backoff.is_empty(), "{backoff:?}");
}

/// Every outcome of a pass is a phase counter by reason, beside the
/// discovery, proof and move timings, so the next reading shows what
/// the lane did and where its time went.
#[test]
fn every_strip_outcome_is_counted_by_reason() {
    let (_owner, _storage, mut broker) = fixture();
    let (_session, _worktree) = closed_with_dependencies(&mut broker, "counted");
    let (_kept, kept_worktree) = closed(&mut broker, "counted kept", |_| {});
    std::fs::create_dir_all(kept_worktree.join("node_modules/dep")).unwrap();
    let (_empty, _empty_worktree) = closed(&mut broker, "counted empty", |_| {});
    let recorder = crate::phase_telemetry::Recorder::default();
    let installed = crate::phase_telemetry::install(recorder.clone());

    let report = strip_pass(&broker);
    drop(installed);

    let (_millis, counts) = recorder.totals();
    let count = |name: &str| counts.get(name).copied().unwrap_or(0);
    assert_eq!(count("checkout_strip_examined"), 3, "{counts:?}");
    assert_eq!(count("checkout_strip_stripped_checkout"), 1, "{counts:?}");
    assert_eq!(count("checkout_strip_stripped_directory"), 2, "{counts:?}");
    assert_eq!(
        count("checkout_strip_stripped_node_modules"),
        2,
        "{counts:?}"
    );
    assert_eq!(count("checkout_strip_found_node_modules"), 3, "{counts:?}");
    assert_eq!(
        count("checkout_strip_refused_witness_missing"),
        1,
        "{counts:?}"
    );
    assert_eq!(count("checkout_strip_nothing_found"), 1, "{counts:?}");
    for span in [
        "checkout_strip_folder_listing",
        "checkout_strip_preconditions",
        "checkout_strip_discover",
        "checkout_strip_prove",
        "checkout_strip_move",
        "checkout_strip_backlog",
    ] {
        assert!(count(span) > 0, "{span}: {counts:?}");
    }
    assert_eq!(
        report.refused.get("witness_missing"),
        Some(&1),
        "{report:#?}"
    );
    let attached = recorder.attachments();
    assert_eq!(
        attached["checkout_strip"]["directories_stripped"],
        serde_json::json!(2),
        "{attached:?}"
    );
}
