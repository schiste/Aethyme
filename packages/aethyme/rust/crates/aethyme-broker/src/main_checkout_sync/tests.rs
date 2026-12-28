use super::*;

use std::process::Command;

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn strings(paths: &[&str]) -> Vec<String> {
    paths.iter().map(|path| (*path).to_string()).collect()
}

fn store(dir: &tempfile::TempDir) -> crate::BrokerStore {
    crate::BrokerStore::open(&dir.path().join("broker.db")).unwrap()
}

/// A repository on `main` tracking `origin/main` at HEAD, whose origin URL
/// does not exist, so every fetch fails.
fn offline_repository() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n/broker.db*\n").unwrap();
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "init"]);
    let head = git(root, &["rev-parse", "HEAD"]);
    git(root, &["update-ref", "refs/remotes/origin/main", &head]);
    let missing = root.join("no-such-remote.git");
    git(
        root,
        &["config", "remote.origin.url", missing.to_str().unwrap()],
    );
    git(
        root,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        ],
    );
    git(root, &["config", "branch.main.remote", "origin"]);
    git(root, &["config", "branch.main.merge", "refs/heads/main"]);
    tmp
}

#[test]
fn config_defaults_and_overrides() {
    assert_eq!(parse_config(None), (SyncConfig::default(), None));
    let table: toml::Value = toml::from_str(
        "auto_sync = false\nsync_interval_minutes = 0\nbehind_threshold_commits = 5\nbehind_threshold_hours = 2\n",
    )
    .unwrap();
    let (config, problem) = parse_config(Some(&table));
    assert_eq!(problem, None);
    assert_eq!(
        config,
        SyncConfig {
            auto_sync: false,
            sync_interval_minutes: 0,
            behind_threshold_commits: 5,
            behind_threshold_hours: 2,
            allow_filters: false,
            stuck_hold_hours: 24,
            stuck_behind_commits: 500,
            regenerable_outputs: Vec::new(),
        }
    );
    assert_eq!(
        config.interval_ms(),
        None,
        "auto_sync off disables the timer"
    );
    let zero = SyncConfig {
        sync_interval_minutes: 0,
        ..SyncConfig::default()
    };
    assert_eq!(zero.interval_ms(), None, "0 minutes disables the timer");
    assert_eq!(SyncConfig::default().interval_ms(), Some(15 * 60_000));

    let wrong: toml::Value =
        toml::from_str("auto_sync = \"yes\"\nsync_interval_minutes = -3\n").unwrap();
    let (config, problem) = parse_config(Some(&wrong));
    assert_eq!(
        config,
        SyncConfig::default(),
        "a wrong key keeps its default"
    );
    let problem = problem.unwrap();
    assert!(problem.contains("auto_sync"), "{problem}");
    assert!(problem.contains("sync_interval_minutes"), "{problem}");
}

#[test]
fn only_the_brokers_own_files_are_broker_owned() {
    for owned in [
        ".aethyme/broker.db",
        ".aethyme/run/gc-lock-waiters/12",
        ".aethyme/logs/x.log",
        ".aethyme/gc.lock",
        ".aethyme/gc-journal-archives/gc-journal-abandoned-1.json",
        ".aethyme/.gc.lock.21193.1794768075467388000",
        ".aethyme/.operator-v0.8.51-maintenance-hold-1689-07d7c92fa5404c30827a/manifest.json",
        ".aethyme/worktrees/session/file",
        ".aethyme/reviews/pr-1/security/file",
    ] {
        assert!(is_broker_owned_path(owned), "{owned}");
    }
    for user in [
        ".aethyme/config.toml",
        ".aethyme/overrides/agents.json",
        ".aethyme/broker.toml",
        ".aethyme/runtime.env",
        ".aethyme/.gc.lock.abc.1",
        ".aethyme/.gc.lock.12",
        ".aethyme/.operator-notes",
        "src/.gc.lock.1.2",
        "README.md",
    ] {
        assert!(!is_broker_owned_path(user), "{user}");
    }
}

#[test]
fn overlap_names_shared_tracked_paths_and_untracked_collisions() {
    let changed = strings(&["src/app.rs", "docs/new.md", "assets/logo.png", "lib"]);
    // A tracked change elsewhere, a tracked change on an updated path, a
    // staged rename whose source the update also changes.
    let tracked = strings(&["README.md", "src/app.rs", "assets/logo.png"]);
    let untracked = strings(&[
        "notes.txt",     // unrelated
        "docs/new.md",   // the update creates this exact path
        "DOCS/NEW.MD",   // same path on a case-insensitive filesystem
        "lib/extra.rs",  // the update writes a file where this directory is
        "src",           // a file where the update needs a directory
        "docs/other.md", // a sibling of an updated path: no collision
    ]);
    assert_eq!(
        overlapping_paths(&changed, &tracked, &untracked),
        strings(&[
            "DOCS/NEW.MD",
            "assets/logo.png",
            "docs/new.md",
            "lib/extra.rs",
            "src",
            "src/app.rs",
        ])
    );
    assert!(overlapping_paths(&changed, &strings(&["README.md"]), &strings(&["x"])).is_empty());
}

fn record(
    behind: u64,
    last_sync_at: Option<i64>,
    reason: Option<SyncReason>,
) -> MainCheckoutStatus {
    MainCheckoutStatus {
        behind: Some(behind),
        ahead: Some(0),
        last_sync_at,
        reason,
        upstream_ref: Some("origin/main".into()),
        ..MainCheckoutStatus::default()
    }
}

#[test]
fn advice_fires_past_the_commit_or_age_threshold() {
    let config = SyncConfig::default();
    let hour = 3_600_000;
    let now = 1_000 * hour;
    let overlap = Some(SyncReason::LocalChangesOverlap);
    assert_eq!(
        behind_verdict(&record(50, Some(now), overlap), &config, now),
        None
    );
    assert_eq!(
        behind_verdict(&record(51, Some(now), overlap), &config, now),
        Some("local_changes_overlap")
    );
    assert_eq!(
        behind_verdict(&record(3, Some(now - 23 * hour), overlap), &config, now),
        None
    );
    assert_eq!(
        behind_verdict(&record(3, Some(now - 25 * hour), overlap), &config, now),
        Some("local_changes_overlap")
    );
    assert_eq!(
        behind_verdict(&record(0, Some(now - 100 * hour), None), &config, now),
        None,
        "a current checkout is never behind"
    );
    let tight = SyncConfig {
        behind_threshold_commits: 2,
        ..config.clone()
    };
    assert_eq!(
        behind_verdict(
            &record(3, Some(now), Some(SyncReason::LocalCommits)),
            &tight,
            now
        ),
        Some("local_commits")
    );
    let mut failing = record(0, Some(now), None);
    failing.fetch_failures = 3;
    failing.last_fetch_at = Some(now - 30 * hour);
    assert_eq!(behind_verdict(&failing, &config, now), Some("fetch_failed"));
    failing.last_fetch_at = Some(now - hour);
    assert_eq!(behind_verdict(&failing, &config, now), None);
    failing.last_fetch_at = None;
    failing.fetch_failing_since = Some(now - hour);
    assert_eq!(
        behind_verdict(&failing, &config, now),
        None,
        "one failed fetch is not an alarm"
    );
    failing.fetch_failing_since = Some(now - 25 * hour);
    assert_eq!(behind_verdict(&failing, &config, now), Some("fetch_failed"));
}

#[test]
fn a_held_attempt_records_reason_paths_and_keeps_the_last_sync_time() {
    let paths = (0..13).map(|n| format!("file-{n:02}")).collect::<Vec<_>>();
    let attempt = Attempt {
        outcome: SyncOutcome::Held(Hold {
            reason: SyncReason::LocalChangesOverlap,
            message: "13 locally changed path(s)".into(),
            command: "git status".into(),
            paths,
        }),
        observed: Observed {
            behind: Some(7),
            ..Observed::default()
        },
        overlap_check: None,
        fast_forward: None,
    };
    let before = MainCheckoutStatus {
        last_sync_at: Some(5),
        ..MainCheckoutStatus::default()
    };
    let state = apply_attempt(before, &attempt, "broker.worker", 100);
    assert_eq!(state.last_result.as_deref(), Some("held"));
    assert_eq!(state.reason, Some(SyncReason::LocalChangesOverlap));
    assert_eq!(state.blocking_paths.len(), BLOCKING_PATH_LIMIT);
    assert_eq!(state.blocking_paths_omitted, 3);
    assert_eq!(state.last_sync_at, Some(5));
    assert_eq!(state.last_attempt_at, Some(100));
    assert_eq!(state.behind_since, Some(100));
    let again = apply_attempt(state, &attempt, "broker.worker", 200);
    assert_eq!(again.behind_since, Some(100), "first seen behind is kept");

    let advanced = Attempt {
        outcome: SyncOutcome::Advanced {
            from: "a".into(),
            to: "b".into(),
            commits: 7,
            remaining: None,
        },
        observed: Observed {
            behind: Some(0),
            ..Observed::default()
        },
        overlap_check: None,
        fast_forward: None,
    };
    let synced = apply_attempt(again, &advanced, "broker.status", 300);
    assert_eq!(synced.last_result.as_deref(), Some("advanced"));
    assert_eq!(synced.last_sync_at, Some(300));
    assert_eq!(synced.reason, None);
    assert!(synced.blocking_paths.is_empty());
    assert_eq!(synced.behind_since, None);
}

#[test]
fn the_timer_slot_is_single_flight_and_switchable() {
    let tmp = tempfile::tempdir().unwrap();
    let store = store(&tmp);
    let root = tmp.path();
    let minute = 60_000;
    assert!(claim_timer_slot(&store, root, 1_000));
    assert!(!claim_timer_slot(&store, root, 1_000), "claimed once");
    assert!(!claim_timer_slot(&store, root, 1_000 + 14 * minute));
    assert!(take_timer_request(&store), "the claim left one request");
    assert!(!take_timer_request(&store), "served once");
    assert!(claim_timer_slot(&store, root, 1_000 + 15 * minute));

    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[main_checkout]\nsync_interval_minutes = 0\n",
    )
    .unwrap();
    assert!(!claim_timer_slot(&store, root, 1_000 + 60 * minute));
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[main_checkout]\nauto_sync = false\n",
    )
    .unwrap();
    assert!(!claim_timer_slot(&store, root, 1_000 + 60 * minute));
}

#[test]
fn a_failed_fetch_is_recorded_and_backs_off() {
    let tmp = offline_repository();
    let root = tmp.path();
    let mut store = store(&tmp);
    let now = 10_000_000;

    assert!(claim_timer_slot(&store, root, now));
    let first = run_timer_lane(&mut store, root, now);
    assert!(
        first.ran && first.fetch_attempted && first.fetch_failed,
        "{first:?}"
    );
    assert_eq!(first.outcome, Some(SyncOutcome::Current), "{first:?}");
    let state = load_state(&store).unwrap();
    assert_eq!(state.fetch_failures, 1);
    assert!(state.fetch_error.is_some());
    assert_eq!(state.fetch_failing_since, Some(now));
    let next = state.next_fetch_at.unwrap();
    assert!(next >= now + 15 * 60_000, "{next}");
    assert_eq!(state.last_result.as_deref(), Some("current"));

    // Requested again before the backoff ends: no fetch, still an attempt.
    store.meta_set(REQUEST_META_KEY, "1").unwrap();
    let second = run_timer_lane(&mut store, root, now + 60_000);
    assert!(second.ran && !second.fetch_attempted, "{second:?}");
    assert_eq!(load_state(&store).unwrap().fetch_failures, 1);

    // After the backoff, it fetches again and the failures add up.
    store.meta_set(REQUEST_META_KEY, "1").unwrap();
    let third = run_timer_lane(&mut store, root, next);
    assert!(third.fetch_attempted && third.fetch_failed, "{third:?}");
    let state = load_state(&store).unwrap();
    assert_eq!(state.fetch_failures, 2);
    assert!(
        state.next_fetch_at.unwrap() - next > next - now,
        "backoff grows"
    );

    // Without a request the lane does nothing.
    let idle = run_timer_lane(&mut store, root, next + 1);
    assert!(!idle.ran);
}

#[test]
fn the_timer_lane_does_nothing_when_disabled() {
    let tmp = offline_repository();
    let root = tmp.path();
    let mut store = store(&tmp);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/config.toml"),
        "[main_checkout]\nauto_sync = false\n",
    )
    .unwrap();
    store.meta_set(REQUEST_META_KEY, "1").unwrap();
    let report = run_timer_lane(&mut store, root, 1);
    assert!(!report.ran && !report.fetch_attempted, "{report:?}");
    assert!(load_state(&store).is_none());
}

fn set_mtime(path: &Path, when: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

fn dead_pid() -> u32 {
    let mut child = Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

fn staging_name(pid: u32, created: SystemTime) -> String {
    let nanos = created
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!(".gc.lock.{pid}.{nanos}")
}

#[test]
fn staged_gc_lock_files_are_swept_only_when_provably_stale() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join(".aethyme");
    std::fs::create_dir_all(&state).unwrap();
    let now = SystemTime::now();
    // Just past the one-hour floor, and after PID 1 started.
    let old = now - Duration::from_secs(61 * 60);
    let dead = dead_pid();
    // PID 1 is alive and is not this test, so it only "created" the file.
    let live = 1;

    let stale = state.join(staging_name(dead, old));
    let young = state.join(staging_name(dead, now));
    let alive = state.join(staging_name(live, old));
    for path in [&stale, &young, &alive] {
        std::fs::write(path, "1\n").unwrap();
    }
    set_mtime(&stale, old);
    set_mtime(&alive, old);
    // Not litter: left alone whatever its age.
    std::fs::write(state.join("config.toml"), "").unwrap();
    std::fs::write(state.join("runtime.env"), "").unwrap();

    let sweep = sweep_broker_litter(tmp.path(), now);
    assert_eq!(sweep.swept, 1, "{sweep:?}");
    assert!(!stale.exists(), "dead PID, old enough, lock not held");
    assert!(young.exists() && alive.exists());
    assert_eq!(sweep.kept_by_reason.get("too_young"), Some(&1), "{sweep:?}");
    assert_eq!(sweep.kept_by_reason.get("pid_alive"), Some(&1), "{sweep:?}");
    assert!(state.join("config.toml").exists() && state.join("runtime.env").exists());

    // A staged file of the live process that holds `gc.lock`: kept.
    std::fs::remove_file(&alive).unwrap();
    std::fs::remove_file(&young).unwrap();
    let own = std::process::id();
    let held = state.join(staging_name(own, old));
    std::fs::write(&held, "1\n").unwrap();
    set_mtime(&held, old);
    std::fs::write(state.join("gc.lock"), format!("{own}\n")).unwrap();
    let sweep = sweep_broker_litter(tmp.path(), now);
    assert_eq!(sweep.swept, 0, "{sweep:?}");
    assert_eq!(sweep.kept_by_reason.get("lock_held"), Some(&1), "{sweep:?}");
    assert!(held.exists());
}

fn write_hold(state: &Path, name: &str, phase: &str, repository: &Path) -> std::path::PathBuf {
    let hold = state.join(name);
    std::fs::create_dir_all(&hold).unwrap();
    std::fs::write(
        hold.join("manifest.json"),
        serde_json::json!({
            "changed": 1,
            "phase": phase,
            "plan_sha256": "00",
            "repository": repository,
            "schema_version": 1,
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(hold.join("item-01.json"), "{}").unwrap();
    hold
}

#[test]
fn completed_maintenance_holds_are_swept_after_a_day_and_nothing_else() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let state = root.join(".aethyme");
    std::fs::create_dir_all(&state).unwrap();
    let now = SystemTime::now() + Duration::from_secs(2 * 24 * 60 * 60);

    let complete = write_hold(
        &state,
        ".operator-v1.2.3-maintenance-hold-7-aa",
        "complete",
        root,
    );
    let running = write_hold(
        &state,
        ".operator-v1.2.4-maintenance-hold-8-bb",
        "applying",
        root,
    );
    let foreign = write_hold(
        &state,
        ".operator-v1.2.5-maintenance-hold-9-cc",
        "complete",
        &root.join("elsewhere"),
    );
    let extra = write_hold(
        &state,
        ".operator-v1.2.6-maintenance-hold-10-dd",
        "complete",
        root,
    );
    std::fs::write(extra.join("notes.txt"), "keep").unwrap();

    let sweep = sweep_broker_litter(root, now);
    assert_eq!(sweep.swept, 1, "{sweep:?}");
    assert!(!complete.exists());
    assert!(running.exists() && foreign.exists() && extra.exists());
    assert_eq!(
        sweep.kept_by_reason.get("hold_incomplete"),
        Some(&1),
        "{sweep:?}"
    );
    assert_eq!(
        sweep.kept_by_reason.get("foreign_repository"),
        Some(&1),
        "{sweep:?}"
    );
    assert_eq!(
        sweep.kept_by_reason.get("unknown_content"),
        Some(&1),
        "{sweep:?}"
    );

    let recent = write_hold(
        &state,
        ".operator-v1.2.7-maintenance-hold-11-ee",
        "complete",
        root,
    );
    let sweep = sweep_broker_litter(root, SystemTime::now());
    assert!(recent.exists());
    assert_eq!(
        sweep.kept_by_reason.get("hold_recent"),
        Some(&1),
        "{sweep:?}"
    );
}

/// An offline repository whose `base` files are committed at HEAD (`from`),
/// with `origin/main` at `to`: one commit per `upstream` file on top.
fn behind_repository(
    base: &[(&str, &str)],
    upstream: &[(&str, &str)],
) -> (tempfile::TempDir, String, String) {
    let tmp = offline_repository();
    let root = tmp.path();
    if !base.is_empty() {
        for (path, body) in base {
            if let Some(parent) = root.join(path).parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(root.join(path), body).unwrap();
            git(root, &["add", "-f", path]);
        }
        git(root, &["commit", "-qm", "base"]);
    }
    let from = git(root, &["rev-parse", "HEAD"]);
    for (path, body) in upstream {
        if let Some(parent) = root.join(path).parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(root.join(path), body).unwrap();
        git(root, &["add", "-f", path]);
        git(root, &["commit", "-qm", &format!("upstream {path}")]);
    }
    let to = git(root, &["rev-parse", "HEAD"]);
    git(root, &["update-ref", "refs/remotes/origin/main", &to]);
    git(root, &["reset", "-q", "--hard", &from]);
    (tmp, from, to)
}

fn dirty_options() -> AttemptOptions {
    AttemptOptions::foreground(&SyncConfig::default(), true)
}

fn head(root: &Path) -> String {
    git(root, &["rev-parse", "HEAD"])
}

fn dead_marker(from: &str, to: &str) -> MoveMarker {
    MoveMarker {
        schema_version: 1,
        branch: "main".into(),
        from: from.into(),
        to: to.into(),
        started_at: 1,
        pid: dead_pid(),
    }
}

#[test]
fn an_interruption_after_the_tree_update_is_finished_by_the_next_attempt() {
    let (tmp, from, to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    std::fs::write(root.join("README.md"), "local edit\n").unwrap();
    let checkout = GitRepo::discover(root).unwrap();

    let step = move_step(&checkout, root, "main", &from, &to, &mut || false);
    assert_eq!(step, StepResult::Interrupted);
    assert_eq!(head(root), from, "the ref moves last");
    assert_eq!(std::fs::read(root.join("up.txt")).unwrap(), b"up\n");
    assert!(
        marker_path(root).exists(),
        "the marker survives the interruption"
    );
    assert!(interrupted_advice(root).is_some());

    let attempt = attempt(&checkout, root, dirty_options());
    assert_eq!(attempt.outcome, SyncOutcome::Current, "{attempt:?}");
    assert_eq!(head(root), to, "recovery finished the move");
    assert!(!marker_path(root).exists());
    assert!(interrupted_advice(root).is_none());
    assert_eq!(
        std::fs::read(root.join("README.md")).unwrap(),
        b"local edit\n"
    );
    assert_eq!(git(root, &["diff", "--cached", "--name-only"]), "");
    assert_eq!(git(root, &["status", "--porcelain"]), "M README.md");
}

#[test]
fn a_marker_from_before_the_tree_update_is_dropped_and_the_move_retried() {
    let (tmp, from, to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    assert!(write_marker_new(root, &dead_marker(&from, &to)).unwrap());
    let checkout = GitRepo::discover(root).unwrap();

    let attempt = attempt(&checkout, root, dirty_options());
    assert!(
        matches!(&attempt.outcome, SyncOutcome::Advanced { to: reached, remaining: None, .. } if *reached == to),
        "{attempt:?}"
    );
    assert_eq!(head(root), to);
    assert!(!marker_path(root).exists());
}

#[test]
fn a_partly_written_move_is_held_with_its_marker_and_advice() {
    let (tmp, from, to) = behind_repository(&[], &[("one.txt", "one\n"), ("two.txt", "two\n")]);
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    assert!(write_marker_new(root, &dead_marker(&from, &to)).unwrap());
    // A tree update cut off after writing one of its two files.
    std::fs::write(root.join("one.txt"), "one\n").unwrap();
    let checkout = GitRepo::discover(root).unwrap();
    assert_eq!(
        classify_tree(&checkout, root, &from, &to).unwrap(),
        TreeState::Partial
    );

    let first = attempt(&checkout, root, dirty_options());
    match &first.outcome {
        SyncOutcome::Held(hold) => assert_eq!(hold.reason, SyncReason::Interrupted, "{hold:?}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(head(root), from);
    assert!(
        marker_path(root).exists(),
        "an unproven state keeps the marker"
    );
    let advice = interrupted_advice(root).unwrap();
    assert_eq!(advice.id, INTERRUPTED_ADVICE_ID);
    assert!(advice.commands.iter().any(|c| c.contains("rev-parse HEAD")));
    assert!(
        advice
            .commands
            .iter()
            .any(|c| c.contains(&format!("diff --stat {from} {to}")))
    );
    // Still held on the next attempt: never Current, never a new move.
    let again = attempt(&checkout, root, dirty_options());
    assert!(matches!(again.outcome, SyncOutcome::Held(_)), "{again:?}");
}

#[test]
fn a_concurrent_commit_stops_the_move_without_guessing() {
    let (tmp, from, to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    std::fs::write(root.join("README.md"), "local edit\n").unwrap();
    let checkout = GitRepo::discover(root).unwrap();

    // Between the check and the move.
    let tree = git(root, &["rev-parse", &format!("{from}^{{tree}}")]);
    let early = git(root, &["commit-tree", &tree, "-p", &from, "-m", "early"]);
    git(root, &["update-ref", "refs/heads/main", &early]);
    let step = move_step(&checkout, root, "main", &from, &to, &mut || true);
    assert!(matches!(step, StepResult::Refused(_)), "{step:?}");
    assert_eq!(head(root), early);
    assert!(!root.join("up.txt").exists());
    assert!(!marker_path(root).exists());
    git(root, &["update-ref", "refs/heads/main", &from]);

    // Between the tree update and the ref swap, another commit takes HEAD
    // somewhere that is neither end: the tree and marker are left alone.
    let mut concurrent = String::new();
    let step = move_step(&checkout, root, "main", &from, &to, &mut || {
        concurrent = git(root, &["commit-tree", &tree, "-p", &from, "-m", "late"]);
        git(root, &["update-ref", "refs/heads/main", &concurrent]);
        true
    });
    assert!(matches!(step, StepResult::Unresolved(_)), "{step:?}");
    assert_eq!(head(root), concurrent, "the other writer's ref is kept");
    assert_eq!(
        std::fs::read(root.join("up.txt")).unwrap(),
        b"up\n",
        "the tree is not touched"
    );
    assert!(marker_path(root).exists(), "the marker is kept");
    assert!(interrupted_advice(root).is_some());
    assert_eq!(
        std::fs::read(root.join("README.md")).unwrap(),
        b"local edit\n"
    );
}

#[test]
fn a_concurrent_fast_forward_to_the_target_completes_the_move() {
    let (tmp, from, to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    std::fs::write(root.join("README.md"), "local edit\n").unwrap();
    let checkout = GitRepo::discover(root).unwrap();

    let step = move_step(&checkout, root, "main", &from, &to, &mut || {
        git(root, &["update-ref", "refs/heads/main", &to]);
        true
    });
    assert_eq!(step, StepResult::Moved);
    assert_eq!(head(root), to);
    assert!(!marker_path(root).exists());
    assert_eq!(std::fs::read(root.join("up.txt")).unwrap(), b"up\n");
    assert_eq!(git(root, &["diff", "--cached", "--name-only"]), "");
    assert_eq!(git(root, &["status", "--porcelain"]), "M README.md");
    let next = attempt(&checkout, root, dirty_options());
    assert_eq!(next.outcome, SyncOutcome::Current, "{next:?}");
}

#[test]
fn a_concurrent_fast_forward_past_the_target_is_left_for_a_person() {
    let (tmp, from, to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    let checkout = GitRepo::discover(root).unwrap();
    let to_tree = git(root, &["rev-parse", &format!("{to}^{{tree}}")]);
    let beyond = git(root, &["commit-tree", &to_tree, "-p", &to, "-m", "beyond"]);

    let step = move_step(&checkout, root, "main", &from, &to, &mut || {
        git(root, &["update-ref", "refs/heads/main", &beyond]);
        true
    });
    assert!(matches!(step, StepResult::Unresolved(_)), "{step:?}");
    assert_eq!(head(root), beyond);
    assert_eq!(std::fs::read(root.join("up.txt")).unwrap(), b"up\n");
    assert!(marker_path(root).exists());
    let next = attempt(&checkout, root, dirty_options());
    match &next.outcome {
        SyncOutcome::Held(hold) => assert_eq!(hold.reason, SyncReason::Interrupted, "{hold:?}"),
        other => panic!("{other:?}"),
    }
    assert!(
        marker_path(root).exists(),
        "never reported current, never moved"
    );
}

#[test]
fn a_ref_swap_that_fails_with_head_unmoved_moves_the_tree_back() {
    let (tmp, from, to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    std::fs::write(root.join("README.md"), "local edit\n").unwrap();
    let checkout = GitRepo::discover(root).unwrap();
    let lock = root.join(git(
        root,
        &["rev-parse", "--git-path", "refs/heads/main.lock"],
    ));

    let step = move_step(&checkout, root, "main", &from, &to, &mut || {
        // A held ref lock makes both swap tries fail without moving HEAD.
        std::fs::write(&lock, "").unwrap();
        true
    });
    std::fs::remove_file(&lock).unwrap();
    assert!(matches!(step, StepResult::Refused(_)), "{step:?}");
    assert_eq!(head(root), from);
    assert!(!root.join("up.txt").exists(), "the tree went back");
    assert!(!marker_path(root).exists());
    assert_eq!(git(root, &["status", "--porcelain"]), "M README.md");
}

#[test]
fn a_large_jump_advances_in_bounded_steps() {
    let (tmp, from, to) =
        behind_repository(&[], &[("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")]);
    let root = tmp.path();
    let checkout = GitRepo::discover(root).unwrap();
    let chain = checkout.fast_forward_steps(&from, &to).unwrap();
    assert_eq!(chain.len(), 3);
    let (target, changes) = plan_step(&checkout, &from, &to, 1).unwrap();
    assert_eq!(target, chain[0]);
    assert_eq!(changes, vec![(b'A', "a.txt".to_string())]);
    let (target, _) = plan_step(&checkout, &from, &to, 2).unwrap();
    assert_eq!(target, chain[1]);
    assert_eq!(plan_step(&checkout, &from, &to, 3).unwrap().0, to);

    let options = AttemptOptions {
        step_max_paths: 1,
        max_steps: 2,
        ..dirty_options()
    };
    let first = attempt(&checkout, root, options.clone());
    assert!(
        matches!(&first.outcome, SyncOutcome::Advanced { to: reached, commits: 2, .. } if *reached == chain[1]),
        "{first:?}"
    );
    assert_eq!(first.observed.behind, Some(1));
    let second = attempt(&checkout, root, options);
    assert!(
        matches!(&second.outcome, SyncOutcome::Advanced { to: reached, .. } if *reached == to),
        "{second:?}"
    );
    assert!(!marker_path(root).exists());
}

#[test]
fn filters_on_updated_paths_hold_the_move_unless_allowed() {
    let (tmp, _from, to) = behind_repository(
        &[(".gitattributes", "*.bin filter=demo\n")],
        &[("data.bin", "payload\n")],
    );
    let root = tmp.path();
    git(root, &["config", "filter.demo.smudge", "cat"]);
    git(root, &["config", "filter.demo.clean", "cat"]);
    let checkout = GitRepo::discover(root).unwrap();

    let held = attempt(&checkout, root, dirty_options());
    match &held.outcome {
        SyncOutcome::Held(hold) => assert_eq!(hold.reason, SyncReason::FiltersConfigured),
        other => panic!("{other:?}"),
    }
    assert!(!root.join("data.bin").exists());

    let allowed = AttemptOptions {
        allow_filters: true,
        ..dirty_options()
    };
    let moved = attempt(&checkout, root, allowed);
    assert!(
        matches!(moved.outcome, SyncOutcome::Advanced { .. }),
        "{moved:?}"
    );
    assert_eq!(head(root), to);
}

#[test]
fn an_ignored_file_where_the_update_writes_holds_the_move() {
    let (tmp, from, _to) = behind_repository(
        &[(".gitignore", "/.aethyme/\n/broker.db*\n*.cache\n")],
        &[("data.cache", "upstream\n")],
    );
    let root = tmp.path();
    std::fs::write(root.join("data.cache"), "local ignored\n").unwrap();
    let checkout = GitRepo::discover(root).unwrap();

    let attempt = attempt(&checkout, root, dirty_options());
    match &attempt.outcome {
        SyncOutcome::Held(hold) => {
            assert_eq!(hold.reason, SyncReason::LocalChangesOverlap);
            assert_eq!(hold.paths, vec!["data.cache".to_string()]);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(head(root), from);
    assert_eq!(
        std::fs::read(root.join("data.cache")).unwrap(),
        b"local ignored\n"
    );
}

#[test]
fn status_moves_only_a_clean_checkout() {
    let (tmp, from, to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    std::fs::write(root.join("notes.txt"), "local\n").unwrap();
    let checkout = GitRepo::discover(root).unwrap();
    let read_only = AttemptOptions::foreground(&SyncConfig::default(), false);

    let attempt_dirty = attempt(&checkout, root, read_only.clone());
    match &attempt_dirty.outcome {
        SyncOutcome::Held(hold) => assert_eq!(hold.reason, SyncReason::DeferredToBackground),
        other => panic!("{other:?}"),
    }
    assert_eq!(head(root), from);

    std::fs::remove_file(root.join("notes.txt")).unwrap();
    let attempt_clean = attempt(&checkout, root, read_only);
    assert!(
        matches!(attempt_clean.outcome, SyncOutcome::Advanced { .. }),
        "{attempt_clean:?}"
    );
    assert_eq!(head(root), to);
}

fn adopt_primary_checkout(root: &Path, diff_base: &str) -> (crate::BrokerStore, i64) {
    let mut store = crate::BrokerStore::open_in_repo(root).unwrap();
    let session = store
        .register_session(&crate::NewSession {
            worktree_path: root.to_string_lossy().into_owned(),
            branch: "main".into(),
            origin: crate::SessionOrigin::Adopted,
            task: Some("adopted on the primary checkout".into()),
            diff_base: Some(diff_base.to_string()),
            adoption_base: None,
            adopted_head: None,
            repository_contract: None,
            pid: None,
            command: None,
            log_path: None,
            agent_identity: None,
        })
        .unwrap();
    // Idle for well over the activity window.
    store.touch_session_activity(session.id, 1).unwrap();
    (store, session.id)
}

fn bind_this_process_as_holder(store: &mut crate::BrokerStore, session_id: i64) {
    let table = crate::session_holder::ProcessTable::snapshot().expect("process table");
    let me = table
        .process(i64::from(std::process::id()))
        .expect("this process is listed");
    store
        .append_event(
            crate::events::SESSION_HOLDER_BOUND,
            Some(session_id),
            Some(&serde_json::to_string(&me).unwrap()),
        )
        .unwrap();
}

#[test]
fn an_adopted_session_is_in_use_only_with_a_live_holder_or_recent_work() {
    use crate::session_holder::RecordedHolderLiveness as Holder;
    let now = 100_000_000;
    let idle = now - 31 * 60 * 1000;
    assert_eq!(
        adopted_session_in_use(false, Holder::Gone, false, idle, now),
        None
    );
    assert_eq!(
        adopted_session_in_use(false, Holder::Unbound, false, idle, now),
        None
    );
    assert_eq!(
        adopted_session_in_use(false, Holder::Alive, false, idle, now),
        Some("holder_alive")
    );
    assert_eq!(
        adopted_session_in_use(false, Holder::Unknown, false, idle, now),
        Some("holder_unknown"),
        "an incomplete process listing holds"
    );
    assert_eq!(
        adopted_session_in_use(true, Holder::Gone, false, idle, now),
        Some("spawned_process_alive")
    );
    assert_eq!(
        adopted_session_in_use(false, Holder::Gone, true, idle, now),
        Some("operation_in_progress")
    );
    assert_eq!(
        adopted_session_in_use(false, Holder::Unbound, false, now - 60_000, now),
        Some("recent_activity")
    );
}

#[test]
fn an_idle_adopted_session_without_a_holder_lets_the_checkout_move_and_is_noted() {
    let (tmp, from, to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    std::fs::write(root.join("README.md"), "local edit\n").unwrap();
    let (store, session) = adopt_primary_checkout(root, &from);
    drop(store);
    let checkout = GitRepo::discover(root).unwrap();

    let attempt = foreground_attempt(&checkout, root, "broker.sync");
    assert!(
        matches!(&attempt.outcome, SyncOutcome::Advanced { to: reached, .. } if *reached == to),
        "{attempt:?}"
    );
    assert_eq!(head(root), to);
    assert_eq!(
        std::fs::read(root.join("README.md")).unwrap(),
        b"local edit\n"
    );

    let store = crate::BrokerStore::open_in_repo(root).unwrap();
    let notes = store.unread_automation_notes(session).unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].message.contains(&from) && notes[0].message.contains(&to));
    assert_eq!(
        store.session(session).unwrap().diff_base.as_deref(),
        Some(to.as_str()),
        "the upstream commits are not counted as the session's"
    );
    assert_eq!(load_state(&store).unwrap().blocking_session_id, None);
}

#[test]
fn an_adopted_session_with_a_live_holder_holds_the_checkout() {
    let (tmp, from, _to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    let (mut store, session) = adopt_primary_checkout(root, &from);
    bind_this_process_as_holder(&mut store, session);
    drop(store);
    let checkout = GitRepo::discover(root).unwrap();

    let attempt = foreground_attempt(&checkout, root, "broker.sync");
    match &attempt.outcome {
        SyncOutcome::Held(hold) => {
            assert_eq!(hold.reason, SyncReason::LiveSession);
            assert!(hold.message.contains("holder_alive"), "{hold:?}");
            assert!(
                hold.message.contains(&format!("session {session}")),
                "{hold:?}"
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(attempt.observed.blocking_session_id, Some(session));
    assert_eq!(head(root), from);
    let store = crate::BrokerStore::open_in_repo(root).unwrap();
    let state = load_state(&store).unwrap();
    assert_eq!(state.reason, Some(SyncReason::LiveSession));
    assert_eq!(state.blocking_session_id, Some(session));
    assert!(store.unread_automation_notes(session).unwrap().is_empty());
}

#[test]
fn an_unknown_process_table_holds_the_checkout() {
    let (tmp, from, _to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    let (mut store, session) = adopt_primary_checkout(root, &from);
    bind_this_process_as_holder(&mut store, session);
    drop(store);
    let checkout = GitRepo::discover(root).unwrap();

    crate::session_holder::deny_process_tables_for_test(true);
    let attempt = foreground_attempt(&checkout, root, "broker.sync");
    crate::session_holder::deny_process_tables_for_test(false);
    match &attempt.outcome {
        SyncOutcome::Held(hold) => {
            assert_eq!(hold.reason, SyncReason::LiveSession);
            assert!(hold.message.contains("holder_unknown"), "{hold:?}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(head(root), from);
}

fn held_paths(attempt: &Attempt) -> Vec<String> {
    match &attempt.outcome {
        SyncOutcome::Held(hold) => {
            assert_eq!(hold.reason, SyncReason::LocalChangesOverlap, "{hold:?}");
            hold.paths.clone()
        }
        other => panic!("expected a hold: {other:?}"),
    }
}

fn moved_to(attempt: &Attempt, to: &str) {
    assert!(
        matches!(&attempt.outcome, SyncOutcome::Advanced { to: reached, remaining: None, .. } if reached == to),
        "{attempt:?}"
    );
}

fn backups(root: &Path) -> Vec<std::path::PathBuf> {
    let directory = root.join(".aethyme/run/main-checkout-replaced");
    let mut found = Vec::new();
    let mut stack = vec![directory];
    while let Some(directory) = stack.pop() {
        for entry in std::fs::read_dir(&directory)
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found
}

const TEMPLATE_PATH: &str = ".claude/skills/aethyme/references/explore.md";

#[test]
fn a_generated_file_with_this_binarys_bytes_is_replaced_and_backed_up() {
    let template = aethyme_enhance::deploy::generated_artifact_contents(TEMPLATE_PATH)
        .into_iter()
        .next()
        .expect("a static deploy target");
    let (tmp, _from, to) = behind_repository(
        &[(TEMPLATE_PATH, "committed generation\n")],
        &[(TEMPLATE_PATH, "next generation\n")],
    );
    let root = tmp.path();
    std::fs::write(root.join(TEMPLATE_PATH), &template).unwrap();
    std::fs::write(root.join("README.md"), "local edit\n").unwrap();
    let checkout = GitRepo::discover(root).unwrap();

    let attempt = attempt(&checkout, root, dirty_options());
    moved_to(&attempt, &to);
    assert_eq!(
        std::fs::read_to_string(root.join(TEMPLATE_PATH)).unwrap(),
        "next generation\n"
    );
    assert_eq!(
        std::fs::read(root.join("README.md")).unwrap(),
        b"local edit\n",
        "unrelated local work is untouched"
    );
    let saved = backups(root);
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(std::fs::read_to_string(&saved[0]).unwrap(), template);
    assert!(!marker_path(root).exists());
}

#[test]
fn an_unedited_generated_policy_document_is_replaced_and_an_edited_one_holds() {
    let generated =
        aethyme_enhance::agents::stamp_generated_policy("# Agent Instructions\n\nbody\n", "0.0.1");
    let (tmp, _from, to) = behind_repository(
        &[("AGENTS.md", "# Agent Instructions\n\ncommitted\n")],
        &[("AGENTS.md", "# Agent Instructions\n\nupstream\n")],
    );
    let root = tmp.path();
    let checkout = GitRepo::discover(root).unwrap();

    // Edited after generation: the receipt no longer hashes the body.
    std::fs::write(
        root.join("AGENTS.md"),
        generated.replace("body", "body with a hand edit"),
    )
    .unwrap();
    let held = attempt(&checkout, root, dirty_options());
    assert_eq!(held_paths(&held), vec!["AGENTS.md".to_string()]);
    assert!(
        matches!(&held.outcome, SyncOutcome::Held(hold) if hold.message.contains("AGENTS.md (edited)")),
        "{held:?}"
    );
    assert!(
        std::fs::read_to_string(root.join("AGENTS.md"))
            .unwrap()
            .contains("hand edit")
    );
    assert!(backups(root).is_empty());

    std::fs::write(root.join("AGENTS.md"), &generated).unwrap();
    let moved = attempt(&checkout, root, dirty_options());
    moved_to(&moved, &to);
    assert_eq!(
        std::fs::read_to_string(root.join("AGENTS.md")).unwrap(),
        "# Agent Instructions\n\nupstream\n"
    );
}

#[test]
fn owner_policy_moves_only_when_it_already_matches_the_update() {
    let tmp = offline_repository();
    let root = tmp.path();
    let config = ".aethyme/config.toml";
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    for body in ["[owner]\nolder = true\n", "[owner]\ncurrent = true\n"] {
        std::fs::write(root.join(config), body).unwrap();
        git(root, &["add", "-f", config]);
        git(root, &["commit", "-qm", "owner policy"]);
    }
    let from = git(root, &["rev-parse", "HEAD"]);
    std::fs::write(root.join(config), "[owner]\nupstream = true\n").unwrap();
    git(root, &["add", "-f", config]);
    git(root, &["commit", "-qm", "upstream policy"]);
    let to = git(root, &["rev-parse", "HEAD"]);
    git(root, &["update-ref", "refs/remotes/origin/main", &to]);
    git(root, &["reset", "-q", "--hard", &from]);
    let checkout = GitRepo::discover(root).unwrap();

    std::fs::write(root.join(config), "[owner]\nmy_uncommitted_edit = true\n").unwrap();
    let held = attempt(&checkout, root, dirty_options());
    assert_eq!(held_paths(&held), vec![config.to_string()]);
    assert!(
        matches!(&held.outcome, SyncOutcome::Held(hold) if hold.message.contains("(owner_edits)")),
        "{held:?}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join(config)).unwrap(),
        "[owner]\nmy_uncommitted_edit = true\n"
    );

    // Exactly an older committed version still holds: the owner may have
    // set it back on purpose.
    std::fs::write(root.join(config), "[owner]\nolder = true\n").unwrap();
    let held = attempt(&checkout, root, dirty_options());
    assert_eq!(held_paths(&held), vec![config.to_string()]);
    assert_eq!(
        std::fs::read_to_string(root.join(config)).unwrap(),
        "[owner]\nolder = true\n"
    );

    // Already the update's bytes: nothing to lose.
    std::fs::write(root.join(config), "[owner]\nupstream = true\n").unwrap();
    let moved = attempt(&checkout, root, dirty_options());
    moved_to(&moved, &to);
    assert_eq!(
        std::fs::read_to_string(root.join(config)).unwrap(),
        "[owner]\nupstream = true\n"
    );
}

#[test]
fn staged_or_non_generated_overlaps_still_hold() {
    let template = aethyme_enhance::deploy::generated_artifact_contents(TEMPLATE_PATH)
        .into_iter()
        .next()
        .unwrap();
    let (tmp, from, _to) = behind_repository(
        &[
            (TEMPLATE_PATH, "committed generation\n"),
            ("src.txt", "base\n"),
        ],
        &[
            (TEMPLATE_PATH, "next generation\n"),
            ("src.txt", "upstream\n"),
        ],
    );
    let root = tmp.path();
    std::fs::write(root.join(TEMPLATE_PATH), &template).unwrap();
    git(root, &["add", "-f", TEMPLATE_PATH]);
    std::fs::write(root.join("src.txt"), "local\n").unwrap();
    let checkout = GitRepo::discover(root).unwrap();

    let held = attempt(&checkout, root, dirty_options());
    assert_eq!(
        held_paths(&held),
        vec![TEMPLATE_PATH.to_string(), "src.txt".to_string()]
    );
    assert_eq!(head(root), from);
    assert_eq!(
        std::fs::read_to_string(root.join(TEMPLATE_PATH)).unwrap(),
        template
    );
    assert!(backups(root).is_empty());
}

#[test]
fn local_bytes_equal_to_the_update_are_not_in_the_way() {
    let (tmp, _from, to) = behind_repository(
        &[("CLAUDE.md", "# Agent Instructions\n\nold\n")],
        &[("CLAUDE.md", "# Agent Instructions\n\nnew\n")],
    );
    let root = tmp.path();
    std::fs::write(root.join("CLAUDE.md"), "# Agent Instructions\n\nnew\n").unwrap();
    let checkout = GitRepo::discover(root).unwrap();

    let attempt = attempt(&checkout, root, dirty_options());
    moved_to(&attempt, &to);
    assert_eq!(git(root, &["status", "--porcelain"]), "");
}

#[test]
fn replaced_generated_files_are_put_back_when_the_tree_update_refuses() {
    let template = aethyme_enhance::deploy::generated_artifact_contents(TEMPLATE_PATH)
        .into_iter()
        .next()
        .unwrap();
    let (tmp, from, to) = behind_repository(
        &[
            (TEMPLATE_PATH, "committed generation\n"),
            ("src.txt", "base\n"),
        ],
        &[
            (TEMPLATE_PATH, "next generation\n"),
            ("src.txt", "upstream\n"),
        ],
    );
    let root = tmp.path();
    std::fs::write(root.join(TEMPLATE_PATH), &template).unwrap();
    let checkout = GitRepo::discover(root).unwrap();
    let judged = judge_generated(&checkout, root, &to, &[TEMPLATE_PATH.to_string()], &[]);
    assert_eq!(judged.replace.len(), 1, "{judged:?}");
    // An edit the preflight did not see makes Git refuse the tree update.
    std::fs::write(root.join("src.txt"), "local\n").unwrap();

    let step = move_step_replacing(
        &checkout,
        root,
        "main",
        &from,
        &to,
        &judged.replace,
        &mut || true,
    );
    let message = match &step {
        StepResult::Refused(message) | StepResult::Unresolved(message) => message.clone(),
        other => panic!("{other:?}"),
    };
    assert!(message.contains("put back"), "{message}");
    assert_eq!(head(root), from);
    assert_eq!(
        std::fs::read_to_string(root.join(TEMPLATE_PATH)).unwrap(),
        template,
        "the generated file is back as it was"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("src.txt")).unwrap(),
        "local\n"
    );
    let saved = backups(root);
    assert_eq!(saved.len(), 1, "{saved:?}");
}

#[test]
fn old_and_excess_backup_sets_are_pruned() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let now = 100 * BACKUP_RETENTION_MS;
    let stamps = (0..(BACKUP_SETS_KEPT as i64 + 3))
        .map(|n| now - n * 1000)
        .chain([now - 2 * BACKUP_RETENTION_MS])
        .collect::<Vec<_>>();
    for stamp in &stamps {
        std::fs::create_dir_all(root.join(stamp.to_string()).join("a")).unwrap();
    }
    std::fs::create_dir_all(root.join("not-a-set")).unwrap();
    prune_backups(root, now);
    let left = std::fs::read_dir(root)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(left.len(), BACKUP_SETS_KEPT + 1, "{left:?}");
    assert!(left.contains("not-a-set"));
    assert!(left.contains(&now.to_string()));
    assert!(!left.contains(&(now - 2 * BACKUP_RETENTION_MS).to_string()));
}

fn held_with(reason: SyncReason, behind: Option<u64>) -> Attempt {
    Attempt {
        outcome: SyncOutcome::Held(Hold {
            reason,
            message: "held".into(),
            command: "git status".into(),
            paths: Vec::new(),
        }),
        observed: Observed {
            behind,
            ..Observed::default()
        },
        overlap_check: None,
        fast_forward: None,
    }
}

#[test]
fn behind_since_marks_the_first_fall_behind_and_clears_only_when_current() {
    let state = apply_attempt(
        MainCheckoutStatus::default(),
        &held_with(SyncReason::LocalChangesOverlap, Some(7)),
        "broker.worker",
        100,
    );
    assert_eq!(state.behind_since, Some(100));
    let state = apply_attempt(
        state,
        &held_with(SyncReason::LocalCommits, Some(9)),
        "broker.worker",
        200,
    );
    assert_eq!(
        state.behind_since,
        Some(100),
        "a new hold reason does not restart the clock"
    );
    // An early hold (a live session) never reaches the upstream, so it
    // cannot say how far behind the checkout is; it says nothing about
    // whether the checkout is current.
    let state = apply_attempt(
        state,
        &held_with(SyncReason::LiveSession, None),
        "broker.worker",
        300,
    );
    assert_eq!(
        state.behind_since,
        Some(100),
        "an attempt that could not measure keeps the clock"
    );
    let current = Attempt {
        outcome: SyncOutcome::Current,
        observed: Observed {
            behind: Some(0),
            ..Observed::default()
        },
        overlap_check: None,
        fast_forward: None,
    };
    let state = apply_attempt(state, &current, "broker.worker", 400);
    assert_eq!(state.behind_since, None, "current clears it");
    let state = apply_attempt(
        state,
        &held_with(SyncReason::LocalChangesOverlap, Some(2)),
        "broker.worker",
        500,
    );
    assert_eq!(
        state.behind_since,
        Some(500),
        "falling behind again restarts it"
    );
}

#[test]
fn a_hold_recorded_before_the_checkout_was_moved_by_hand_reads_current() {
    let (tmp, _from, to) =
        behind_repository(&[("src.txt", "base\n")], &[("src.txt", "upstream\n")]);
    let root = tmp.path();
    std::fs::write(root.join("src.txt"), "local\n").unwrap();
    let checkout = GitRepo::discover(root).unwrap();
    let held = attempt(&checkout, root, dirty_options());
    held_paths(&held);
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir);
    save_state(
        &store,
        &apply_attempt(MainCheckoutStatus::default(), &held, "broker.worker", 1_000),
    );

    let same = load_current_state(&store, root, 2_000).unwrap();
    assert_eq!(same.last_result.as_deref(), Some("held"));
    assert_eq!(same.behind, Some(1), "an unmoved HEAD keeps the record");

    git(root, &["reset", "-q", "--hard", &to]);
    let fresh = load_current_state(&store, root, 3_000).unwrap();
    assert_eq!(fresh.last_result.as_deref(), Some("current"));
    assert_eq!(fresh.behind, Some(0));
    assert_eq!(fresh.head.as_deref(), Some(to.as_str()));
    assert_eq!(fresh.reason, None);
    assert!(fresh.blocking_paths.is_empty());
    assert_eq!(fresh.behind_since, None);
    assert_eq!(fresh.last_sync_at, Some(3_000));
    assert_eq!(
        load_state(&store).unwrap().last_result.as_deref(),
        Some("current"),
        "the truth is recorded, so the next reader starts from it"
    );
}

const HOUR_MS: i64 = 3_600_000;

fn held_record(reason: SyncReason, behind: u64, held_hours: i64, now: i64) -> MainCheckoutStatus {
    MainCheckoutStatus {
        branch: Some("main".into()),
        upstream_ref: Some("origin/main".into()),
        head: Some("0123456789abcdef".into()),
        behind: Some(behind),
        ahead: Some(0),
        last_result: Some("held".into()),
        reason: Some(reason),
        blocking_paths: strings(&["design/manifest.json", "docs/a.index.json"]),
        behind_since: Some(now - held_hours * HOUR_MS),
        last_sync_at: Some(now - held_hours * HOUR_MS),
        last_attempt_at: Some(now),
        ..MainCheckoutStatus::default()
    }
}

fn advice_for(state: &MainCheckoutStatus, now: i64) -> Option<crate::StatusAdvice> {
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir);
    save_state(&store, state);
    behind_advice(&store, dir.path(), now)
}

#[test]
fn a_long_hold_or_a_long_way_behind_raises_the_advice_to_blocked() {
    let now = 1_000 * HOUR_MS;
    let warning = advice_for(
        &held_record(SyncReason::LocalChangesOverlap, 60, 2, now),
        now,
    )
    .unwrap();
    assert_eq!(warning.severity, crate::StatusAdviceSeverity::Warning);

    let blocked = advice_for(
        &held_record(SyncReason::LocalChangesOverlap, 60, 30, now),
        now,
    )
    .unwrap();
    assert_eq!(blocked.id, ADVICE_ID);
    assert_eq!(blocked.severity, crate::StatusAdviceSeverity::Blocked);
    for needle in [
        "stuck",
        "local_changes_overlap",
        "30 h",
        "design/manifest.json",
    ] {
        assert!(
            blocked.summary.contains(needle),
            "{needle}: {}",
            blocked.summary
        );
    }
    let commands = blocked.commands.join("\n");
    assert!(
        commands.contains("aethyme broker advanced main-checkout rescue --apply"),
        "{commands}"
    );
    assert!(
        commands.contains("aethyme broker advanced main-checkout rescue   # plan"),
        "{commands}"
    );
    assert!(!commands.contains("stash push"), "{commands}");
    assert!(
        blocked
            .evidence
            .iter()
            .any(|line| line.contains("regenerable_outputs")),
        "{:?}",
        blocked.evidence
    );

    let far = advice_for(&held_record(SyncReason::LocalCommits, 600, 1, now), now).unwrap();
    assert_eq!(far.severity, crate::StatusAdviceSeverity::Blocked);
    let commands = far.commands.join("\n");
    assert!(
        commands.contains("aethyme broker advanced main-checkout rescue --apply"),
        "{commands}"
    );
    assert!(!commands.contains("checkout -B"), "{commands}");

    for deliberate in [SyncReason::Disabled, SyncReason::NotOnDefaultBranch] {
        let advice = advice_for(&held_record(deliberate, 600, 100, now), now).unwrap();
        assert_eq!(
            advice.severity,
            crate::StatusAdviceSeverity::Warning,
            "{deliberate:?} is a chosen state, not a stuck one"
        );
    }
}

#[test]
fn an_agent_is_told_when_the_checkout_is_stuck() {
    let now = 1_000 * HOUR_MS;
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir);
    save_state(
        &store,
        &held_record(SyncReason::LocalChangesOverlap, 60, 2, now),
    );
    assert_eq!(stuck_notice(&store, dir.path(), now), None);

    save_state(
        &store,
        &held_record(SyncReason::LocalChangesOverlap, 60, 30, now),
    );
    let notice = stuck_notice(&store, dir.path(), now).expect("stuck");
    assert_eq!(notice["reason"], "local_changes_overlap");
    let rendered = crate::agent_hook::render_repository_information(&serde_json::json!({
        "count": 1,
        "unavailable_source_count": 0,
        "recorded_stale_sessions": 0,
        "main_checkout_stuck": notice,
    }))
    .expect("a stuck checkout is always rendered");
    assert!(rendered.contains("BLOCKED"), "{rendered}");
    assert!(rendered.contains("local_changes_overlap"), "{rendered}");
    assert!(rendered.contains("main-checkout.behind"), "{rendered}");
}

#[test]
fn the_stuck_thresholds_and_regenerable_outputs_are_configurable() {
    let table: toml::Value = toml::from_str(
        "stuck_hold_hours = 6\nstuck_behind_commits = 100\nregenerable_outputs = [\"design/**\", \"docs/*.index.*\"]\n",
    )
    .unwrap();
    let (config, problem) = parse_config(Some(&table));
    assert_eq!(problem, None);
    assert_eq!(config.stuck_hold_hours, 6);
    assert_eq!(config.stuck_behind_commits, 100);
    assert_eq!(
        config.regenerable_outputs,
        strings(&["design/**", "docs/*.index.*"])
    );

    let wrong: toml::Value =
        toml::from_str("stuck_hold_hours = 0\nregenerable_outputs = \"design/**\"\n").unwrap();
    let (config, problem) = parse_config(Some(&wrong));
    assert_eq!(config.stuck_hold_hours, 24);
    assert!(config.regenerable_outputs.is_empty());
    let problem = problem.unwrap();
    assert!(problem.contains("stuck_hold_hours"), "{problem}");
    assert!(problem.contains("regenerable_outputs"), "{problem}");
}

fn declared(globs: &[&str]) -> AttemptOptions {
    AttemptOptions {
        regenerable_outputs: strings(globs),
        ..dirty_options()
    }
}

#[test]
fn a_declared_regenerable_output_is_backed_up_and_reset_instead_of_holding() {
    let (tmp, from, to) = behind_repository(
        &[("design/out.json", "v1\n"), ("src.txt", "base\n")],
        &[("design/out.json", "v3\n")],
    );
    let root = tmp.path();
    std::fs::write(root.join("design/out.json"), "regenerated locally\n").unwrap();
    std::fs::write(root.join("README.md"), "local edit\n").unwrap();
    let checkout = GitRepo::discover(root).unwrap();

    let undeclared = attempt(&checkout, root, dirty_options());
    assert_eq!(held_paths(&undeclared), vec!["design/out.json".to_string()]);
    assert_eq!(head(root), from);

    let elsewhere = attempt(&checkout, root, declared(&["other/**"]));
    assert_eq!(held_paths(&elsewhere), vec!["design/out.json".to_string()]);

    let moved = attempt(&checkout, root, declared(&["design/**"]));
    moved_to(&moved, &to);
    assert_eq!(
        std::fs::read_to_string(root.join("design/out.json")).unwrap(),
        "v3\n"
    );
    assert_eq!(
        std::fs::read(root.join("README.md")).unwrap(),
        b"local edit\n"
    );
    let saved = backups(root);
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(
        std::fs::read_to_string(&saved[0]).unwrap(),
        "regenerated locally\n",
        "the local bytes are kept in the backup set"
    );
}

#[test]
fn staged_untracked_and_undeclared_changes_still_hold_beside_declared_outputs() {
    // Staged: the declaration covers unstaged modifications only.
    let (tmp, from, _to) = behind_repository(
        &[("design/out.json", "v1\n")],
        &[("design/out.json", "v3\n")],
    );
    let root = tmp.path();
    std::fs::write(root.join("design/out.json"), "staged\n").unwrap();
    git(root, &["add", "design/out.json"]);
    let checkout = GitRepo::discover(root).unwrap();
    let held = attempt(&checkout, root, declared(&["design/**"]));
    assert_eq!(held_paths(&held), vec!["design/out.json".to_string()]);
    assert_eq!(head(root), from);
    assert!(backups(root).is_empty());

    // Untracked: a file in the update's way is never regenerable output.
    let (tmp, from, _to) = behind_repository(
        &[("design/keep.json", "k\n")],
        &[("design/new.json", "u\n")],
    );
    let root = tmp.path();
    std::fs::write(root.join("design/new.json"), "mine\n").unwrap();
    let checkout = GitRepo::discover(root).unwrap();
    let held = attempt(&checkout, root, declared(&["design/**"]));
    assert_eq!(held_paths(&held), vec!["design/new.json".to_string()]);
    assert_eq!(head(root), from);

    // A modified file outside the declared globs holds the whole move.
    let (tmp, from, _to) = behind_repository(
        &[("design/out.json", "v1\n"), ("src.txt", "base\n")],
        &[("design/out.json", "v3\n"), ("src.txt", "upstream\n")],
    );
    let root = tmp.path();
    std::fs::write(root.join("design/out.json"), "regen\n").unwrap();
    std::fs::write(root.join("src.txt"), "local\n").unwrap();
    let checkout = GitRepo::discover(root).unwrap();
    let held = attempt(&checkout, root, declared(&["design/**"]));
    assert_eq!(held_paths(&held), vec!["src.txt".to_string()]);
    assert_eq!(head(root), from);
    assert!(backups(root).is_empty());
    assert_eq!(
        std::fs::read_to_string(root.join("design/out.json")).unwrap(),
        "regen\n",
        "nothing is reset while the move is held"
    );
}

#[test]
fn nothing_under_the_aethyme_directory_is_declarable_as_regenerable() {
    let (tmp, from, _to) = behind_repository(
        &[(".aethyme/overrides/agents.json", "{\"a\":1}\n")],
        &[(".aethyme/overrides/agents.json", "{\"a\":2}\n")],
    );
    let root = tmp.path();
    std::fs::write(root.join(".aethyme/overrides/agents.json"), "{\"a\":9}\n").unwrap();
    let checkout = GitRepo::discover(root).unwrap();
    let held = attempt(&checkout, root, declared(&["**"]));
    assert_eq!(
        held_paths(&held),
        vec![".aethyme/overrides/agents.json".to_string()]
    );
    assert_eq!(head(root), from);
}

#[test]
fn a_hold_recorded_before_head_was_read_is_returned_as_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir);
    let state = apply_attempt(
        MainCheckoutStatus::default(),
        &held_with(SyncReason::NotOnDefaultBranch, None),
        "broker.status",
        100,
    );
    assert_eq!(state.head, None);
    save_state(&store, &state);
    assert_eq!(
        load_current_state(&store, dir.path(), 200),
        Some(state),
        "no recorded head means nothing to compare, never a missing state"
    );
}

/// A checkout the broker kept in step and somebody then detached: the sync
/// stops before counting commits, so no threshold on them would ever fire.
/// Once it is back on a branch the warning ends without another attempt.
#[test]
fn a_followed_checkout_left_on_no_branch_is_reported_until_it_is_back() {
    let now = 1_000 * HOUR_MS;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("checkout");
    std::fs::create_dir_all(&root).unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "one"]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    git(&["switch", "-q", "--detach"]);
    std::fs::write(root.join(".git/MERGE_HEAD"), "").unwrap();
    let store = store(&dir);
    let detached = MainCheckoutStatus {
        last_result: Some("held".into()),
        reason: Some(SyncReason::Detached),
        last_sync_at: Some(now - HOUR_MS),
        last_attempt_at: Some(now),
        ..MainCheckoutStatus::default()
    };

    // Never kept in step by the broker: not a move away from anything.
    save_state(
        &store,
        &MainCheckoutStatus {
            last_sync_at: None,
            ..detached.clone()
        },
    );
    assert_eq!(stuck_notice(&store, &root, now), None);
    assert!(behind_advice(&store, &root, now).is_none());
    assert_eq!(start_reminder(&store, &root, now), None);

    save_state(&store, &detached);
    assert_eq!(
        stuck_notice(&store, &root, now).expect("reported")["reason"],
        "detached"
    );
    let advice = behind_advice(&store, &root, now).expect("advice");
    assert_eq!(advice.severity, crate::StatusAdviceSeverity::Blocked);
    assert!(advice.summary.contains("on no branch"), "{advice:?}");
    assert!(
        advice.summary.contains("a merge is in progress"),
        "{advice:?}"
    );
    assert!(
        advice
            .commands
            .iter()
            .any(|command| command.contains(" switch ")),
        "{advice:?}"
    );
    let line = start_reminder(&store, &root, now).expect("start warns");
    assert!(line.starts_with("warning:"), "{line}");

    std::fs::remove_file(root.join(".git/MERGE_HEAD")).unwrap();
    // JJ detaches a colocated checkout on purpose, and says so in the reflog.
    git(&["commit", "-q", "--allow-empty", "-m", "two"]);
    git(&["update-ref", "-m", "export from jj", "HEAD", "HEAD~1"]);
    assert_eq!(stuck_notice(&store, &root, now), None);
    assert!(behind_advice(&store, &root, now).is_none());
    assert_eq!(start_reminder(&store, &root, now), None);

    git(&["switch", "-q", "main"]);
    assert_eq!(stuck_notice(&store, &root, now), None);
    assert!(behind_advice(&store, &root, now).is_none());
    assert_eq!(start_reminder(&store, &root, now), None);
}

fn hold_of(attempt: &Attempt) -> &Hold {
    match &attempt.outcome {
        SyncOutcome::Held(hold) => hold,
        other => panic!("expected a hold, got {other:?}"),
    }
}

/// Delete the loose object for `spec`, so Git can name it but not read it.
fn drop_object(root: &Path, spec: &str) {
    let id = git(root, &["rev-parse", spec]);
    std::fs::remove_file(root.join(".git/objects").join(&id[..2]).join(&id[2..])).unwrap();
}

/// Run one attempt and require a hold for `reason` with the branch and the
/// working file left as they were.
fn refused(
    root: &Path,
    from: &str,
    options: AttemptOptions,
    reason: SyncReason,
    message: &str,
) -> Attempt {
    let checkout = GitRepo::discover(root).unwrap();
    let readme = std::fs::read(root.join("README.md")).unwrap();
    let attempt = attempt(&checkout, root, options);
    let hold = hold_of(&attempt);
    assert_eq!(hold.reason, reason, "{attempt:?}");
    assert!(hold.message.contains(message), "{hold:?}");
    assert_eq!(git(root, &["rev-parse", "refs/heads/main"]), from);
    assert_eq!(std::fs::read(root.join("README.md")).unwrap(), readme);
    assert!(!root.join("up.txt").exists(), "nothing was checked out");
    attempt
}

#[test]
fn an_unreadable_head_or_marker_holds_without_moving() {
    let (tmp, from, _to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    let checkout = GitRepo::discover(root).unwrap();

    std::fs::create_dir_all(root.join(".aethyme/run")).unwrap();
    std::fs::write(marker_path(root), "{not json").unwrap();
    let attempted = refused(
        root,
        &from,
        dirty_options(),
        SyncReason::Interrupted,
        "unreadable move marker",
    );
    assert!(hold_of(&attempted).command.starts_with("cat "));
    assert_eq!(std::fs::read(marker_path(root)).unwrap(), b"{not json");
    std::fs::remove_file(marker_path(root)).unwrap();

    let head_file = std::fs::read(root.join(".git/HEAD")).unwrap();
    std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/unborn\n").unwrap();
    let attempted = attempt(&checkout, root, dirty_options());
    let hold = hold_of(&attempted);
    assert_eq!(hold.reason, SyncReason::InspectionFailed, "{hold:?}");
    assert!(hold.message.contains("current branch"), "{hold:?}");
    assert_eq!(attempted.observed, Observed::default());
    std::fs::write(root.join(".git/HEAD"), head_file).unwrap();
    assert_eq!(head(root), from);
}

#[test]
fn a_disabled_or_hidden_checkout_is_measured_and_not_moved() {
    let (tmp, from, to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();

    let off = AttemptOptions {
        allow_move: false,
        ..dirty_options()
    };
    let attempted = refused(root, &from, off, SyncReason::Disabled, "auto_sync = false");
    assert!(hold_of(&attempted).command.contains("merge --ff-only"));
    assert_eq!(attempted.observed.behind, Some(1));
    assert_eq!(attempted.observed.upstream_head.as_deref(), Some(&*to));

    git(root, &["update-index", "--assume-unchanged", "README.md"]);
    std::fs::write(root.join("README.md"), "hidden edit\n").unwrap();
    let attempted = refused(
        root,
        &from,
        dirty_options(),
        SyncReason::HiddenLocalState,
        "assume-unchanged",
    );
    assert!(hold_of(&attempted).command.ends_with("ls-files -v"));
    git(
        root,
        &["update-index", "--no-assume-unchanged", "README.md"],
    );

    git(root, &["config", "core.sparseCheckout", "true"]);
    refused(
        root,
        &from,
        dirty_options(),
        SyncReason::HiddenLocalState,
        "sparse checkout",
    );
}

#[test]
fn an_index_or_tree_git_cannot_read_holds_as_an_inspection_failure() {
    // The index cannot be listed.
    let (tmp, from, _to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    std::fs::write(root.join(".git/index"), "not an index").unwrap();
    refused(
        root,
        &from,
        dirty_options(),
        SyncReason::InspectionFailed,
        "index entry flags",
    );

    // HEAD's tree is missing, so local changes cannot be listed.
    let (tmp, from, _to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    drop_object(root, &format!("{from}^{{tree}}"));
    let attempted = refused(
        root,
        &from,
        dirty_options(),
        SyncReason::InspectionFailed,
        "local changes",
    );
    assert_eq!(attempted.observed.local_changes, None);

    // The upstream tree is missing, so the update's paths are unknown.
    let (tmp, from, to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    drop_object(root, &format!("{to}^{{tree}}"));
    let attempted = refused(
        root,
        &from,
        dirty_options(),
        SyncReason::InspectionFailed,
        "update's paths",
    );
    assert_eq!(attempted.fast_forward, None);
}

#[test]
fn an_attempt_with_no_step_budget_holds() {
    let (tmp, from, _to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    for options in [
        AttemptOptions {
            max_steps: 0,
            ..dirty_options()
        },
        AttemptOptions {
            deadline: Some(Instant::now()),
            ..dirty_options()
        },
    ] {
        let attempted = refused(
            root,
            &from,
            options,
            SyncReason::InspectionFailed,
            "no step fitted",
        );
        assert_eq!(attempted.observed.behind, Some(1));
    }
}

#[test]
fn a_stopped_or_contested_step_is_reported_as_interrupted_with_its_marker_kept() {
    // Stopped between the tree update and the ref update.
    let (tmp, from, to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    let checkout = GitRepo::discover(root).unwrap();
    let attempted = attempt_with(&checkout, root, dirty_options(), &mut || false);
    let hold = hold_of(&attempted);
    assert_eq!(hold.reason, SyncReason::Interrupted, "{hold:?}");
    assert!(hold.message.contains("between its tree update"), "{hold:?}");
    assert_eq!(head(root), from);
    let marker = read_marker(root).unwrap().expect("the marker is kept");
    assert_eq!((marker.from, marker.to), (from.clone(), to.clone()));

    // HEAD moved to a third commit during the step.
    let (tmp, from, to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    let checkout = GitRepo::discover(root).unwrap();
    let mut third = String::new();
    let attempted = attempt_with(&checkout, root, dirty_options(), &mut || {
        let tree = git(root, &["rev-parse", &format!("{from}^{{tree}}")]);
        third = git(root, &["commit-tree", &tree, "-p", &from, "-m", "mine"]);
        git(root, &["update-ref", "refs/heads/main", &third]);
        true
    });
    let hold = hold_of(&attempted);
    assert_eq!(hold.reason, SyncReason::Interrupted, "{hold:?}");
    assert!(hold.message.contains(&third), "{hold:?}");
    assert_eq!(head(root), third, "the other writer's commit stays");
    assert_ne!(third, to);
    assert!(marker_path(root).exists());
}

#[cfg(unix)]
#[test]
fn a_move_whose_marker_cannot_be_written_is_refused() {
    use std::os::unix::fs::PermissionsExt as _;
    let (tmp, from, _to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    let run = root.join(".aethyme/run");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o500)).unwrap();
    // A privileged test process writes anyway; the refusal cannot be staged.
    if std::fs::write(run.join("probe"), "").is_ok() {
        return;
    }
    let checkout = GitRepo::discover(root).unwrap();
    let attempted = attempt(&checkout, root, dirty_options());
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
    let hold = hold_of(&attempted);
    assert_eq!(hold.reason, SyncReason::GitRefused, "{hold:?}");
    assert!(hold.message.contains("move marker"), "{hold:?}");
    assert_eq!(head(root), from);
    assert!(!root.join("up.txt").exists());
}

#[test]
fn an_upstream_that_changes_between_steps_stops_after_the_checked_commits() {
    let (tmp, from, to) = behind_repository(&[], &[("one.txt", "1\n"), ("two.txt", "2\n")]);
    let root = tmp.path();
    let first = git(root, &["rev-parse", &format!("{to}^")]);
    let checkout = GitRepo::discover(root).unwrap();
    let options = AttemptOptions {
        max_steps: 8,
        step_max_paths: 1,
        ..dirty_options()
    };
    let attempted = attempt_with(&checkout, root, options, &mut || {
        git(root, &["update-ref", "refs/remotes/origin/main", &from]);
        true
    });
    let SyncOutcome::Advanced {
        to: reached,
        commits,
        remaining: Some(hold),
        ..
    } = &attempted.outcome
    else {
        panic!("{attempted:?}");
    };
    assert_eq!((reached.as_str(), *commits), (first.as_str(), 1));
    assert_eq!(hold.reason, SyncReason::ChangedDuringPreflight);
    assert_eq!(head(root), first);
    assert!(!root.join("two.txt").exists());
}

/// A Git directory whose path spans two lines makes the marker listing
/// unparsable, so no operation can be ruled out.
#[cfg(unix)]
#[test]
fn an_unparsable_operation_check_holds_the_checkout() {
    let (tmp, from, _to) = behind_repository(&[], &[("up.txt", "up\n")]);
    let root = tmp.path();
    let elsewhere = tempfile::tempdir().unwrap();
    let git_dir = elsewhere.path().join("git\ndir");
    std::fs::rename(root.join(".git"), &git_dir).unwrap();
    std::fs::write(
        root.join(".git"),
        format!("gitdir: {}\n", git_dir.display()),
    )
    .unwrap();
    let checkout = GitRepo::discover(root).unwrap();
    let attempted = attempt(&checkout, root, dirty_options());
    let hold = hold_of(&attempted);
    assert_eq!(hold.reason, SyncReason::InspectionFailed, "{hold:?}");
    assert!(hold.message.contains("Git operation"), "{hold:?}");
    assert!(!root.join("up.txt").exists());
    std::fs::remove_file(root.join(".git")).unwrap();
    std::fs::rename(&git_dir, root.join(".git")).unwrap();
    assert_eq!(head(root), from);
}

#[test]
fn a_generated_file_edited_after_its_proof_is_not_replaced() {
    let tmp = offline_repository();
    let root = tmp.path();
    let checkout = crate::git::GitRepo::discover(root).unwrap();
    let file = root.join("README.md");
    let backups = root.join(".aethyme/run/main-checkout-replaced");
    std::fs::write(&file, "proven\n").unwrap();
    let blob = checkout
        .hash_working_files(&strings(&["README.md"]))
        .unwrap()
        .remove(0);
    let replace = [Replacement {
        path: "README.md".into(),
        blob,
        proof: "declared_regenerable",
    }];
    std::fs::write(&file, "edited since the proof\n").unwrap();

    let refused = replace_generated_files(&checkout, root, &replace);

    assert_eq!(
        refused.unwrap_err(),
        "a generated file changed after it was proven; nothing was replaced"
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "edited since the proof\n"
    );
    assert!(!backups.exists(), "no backup set for a refusal");

    // Control: the proven bytes are backed up there and replaced.
    std::fs::write(&file, "proven\n").unwrap();
    let backup = replace_generated_files(&checkout, root, &replace).unwrap();
    assert!(backups.is_dir());
    assert_eq!(
        std::fs::read_to_string(backup.join("README.md")).unwrap(),
        "proven\n"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "fixture\n");
}
