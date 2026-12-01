use super::*;
use std::time::{Duration, Instant, SystemTime};

pub(crate) const DAY: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) fn gate_dir(root: &Path) -> std::path::PathBuf {
    let dir = root.join(GATE_LOG_DIR);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub(crate) fn log(dir: &Path, name: &str, age: Duration, body: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(SystemTime::now() - age).unwrap();
    path
}

fn prune_with(
    root: &Path,
    referenced: &ReferencedLogs,
    limits: Limits,
    before: &mut dyn FnMut(Option<Instant>) -> bool,
) -> GateLogPass {
    let mut after = |_bytes: u64| {};
    prune(
        root,
        referenced,
        SystemTime::now(),
        MAX_AGE,
        limits,
        Pacing {
            before,
            after: &mut after,
        },
    )
}

fn prune_now(root: &Path, referenced: &ReferencedLogs) -> GateLogPass {
    prune_with(root, referenced, Limits::DEFAULT, &mut |_| true)
}

#[test]
fn a_log_older_than_a_day_goes_and_a_newer_one_stays() {
    let root = tempfile::tempdir().unwrap();
    let dir = gate_dir(root.path());
    let old = log(&dir, "old.log", DAY + Duration::from_secs(60), "12345");
    let fresh = log(&dir, "fresh.log", DAY - Duration::from_secs(600), "x");

    let pass = prune_now(root.path(), &ReferencedLogs::new());

    assert!(!old.exists(), "a log older than 24 h must be removed");
    assert!(fresh.exists(), "a log newer than 24 h must stay");
    assert_eq!(pass.examined, 2);
    assert_eq!(pass.removed, 1);
    assert_eq!(pass.bytes_removed, 5);
    assert_eq!(pass.kept_referenced, 0);
}

#[test]
fn an_old_log_a_live_row_names_stays() {
    let root = tempfile::tempdir().unwrap();
    let dir = gate_dir(root.path());
    let named = log(&dir, "named.log", 3 * DAY, "n");
    let orphan = log(&dir, "orphan.log", 3 * DAY, "o");
    let referenced: ReferencedLogs = [OsString::from("named.log")].into_iter().collect();

    let pass = prune_now(root.path(), &referenced);

    assert!(named.exists(), "a referenced log must stay");
    assert!(!orphan.exists());
    assert_eq!(pass.kept_referenced, 1);
    assert_eq!(pass.removed, 1);
}

#[test]
fn a_link_is_never_followed_and_nothing_outside_the_directory_goes() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let dir = gate_dir(root.path());
    let target = log(outside.path(), "precious.log", 3 * DAY, "keep");
    std::os::unix::fs::symlink(&target, dir.join("link.log")).unwrap();
    std::fs::create_dir(dir.join("nested.log")).unwrap();
    std::fs::write(dir.join("nested.log").join("inner"), "i").unwrap();

    let pass = prune_now(root.path(), &ReferencedLogs::new());

    assert!(target.exists());
    assert!(dir.join("link.log").symlink_metadata().is_ok());
    assert!(dir.join("nested.log").join("inner").exists());
    assert_eq!(pass.removed, 0);
}

#[test]
fn a_linked_gate_directory_is_left_alone() {
    let root = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let victim = log(elsewhere.path(), "a.log", 3 * DAY, "a");
    std::fs::create_dir_all(root.path().join(".aethyme/logs")).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), root.path().join(GATE_LOG_DIR)).unwrap();

    let pass = prune_now(root.path(), &ReferencedLogs::new());

    assert!(victim.exists());
    assert_eq!(
        (pass.removed, pass.examined, pass.dir_unresolved),
        (0, 0, 1)
    );
}

#[test]
fn a_pass_removes_at_most_the_cap_and_says_it_stopped() {
    let root = tempfile::tempdir().unwrap();
    let dir = gate_dir(root.path());
    for index in 0..5 {
        log(&dir, &format!("{index}.log"), 3 * DAY, "x");
    }
    let limits = Limits {
        remove: 2,
        ..Limits::DEFAULT
    };

    let pass = prune_with(root.path(), &ReferencedLogs::new(), limits, &mut |_| true);

    assert_eq!(pass.removed, 2);
    assert!(pass.capped);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
}

#[test]
fn a_refusing_pacer_stops_the_pass_before_any_unlink() {
    let root = tempfile::tempdir().unwrap();
    let dir = gate_dir(root.path());
    let old = log(&dir, "old.log", 3 * DAY, "x");

    let pass = prune_with(
        root.path(),
        &ReferencedLogs::new(),
        Limits::DEFAULT,
        &mut |_| false,
    );

    assert!(old.exists());
    assert_eq!((pass.removed, pass.paced_stop), (0, 1));
    assert!(pass.capped);
}

#[test]
fn removals_are_reported_to_the_pacer() {
    let root = tempfile::tempdir().unwrap();
    let dir = gate_dir(root.path());
    log(&dir, "a.log", 3 * DAY, "123");
    let mut reported = Vec::new();
    let mut before = |_: Option<Instant>| true;
    let mut after = |bytes: u64| reported.push(bytes);

    prune(
        root.path(),
        &ReferencedLogs::new(),
        SystemTime::now(),
        MAX_AGE,
        Limits::DEFAULT,
        Pacing {
            before: &mut before,
            after: &mut after,
        },
    );

    assert_eq!(reported, vec![3]);
}

#[test]
fn a_linked_ancestor_of_the_gate_directory_is_left_alone() {
    for linked in [".aethyme", ".aethyme/logs"] {
        let root = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let real = elsewhere.path().join(".aethyme/logs/gates");
        std::fs::create_dir_all(&real).unwrap();
        let victim = log(&real, "a.log", 3 * DAY, "a");
        if linked == ".aethyme" {
            std::os::unix::fs::symlink(
                elsewhere.path().join(".aethyme"),
                root.path().join(".aethyme"),
            )
            .unwrap();
        } else {
            std::fs::create_dir_all(root.path().join(".aethyme")).unwrap();
            std::os::unix::fs::symlink(
                elsewhere.path().join(".aethyme/logs"),
                root.path().join(".aethyme/logs"),
            )
            .unwrap();
        }

        let pass = prune_now(root.path(), &ReferencedLogs::new());

        assert!(victim.exists(), "{linked}");
        assert_eq!(pass.removed, 0, "{linked}");
        assert_eq!(pass.dir_unresolved, 1, "{linked}");
    }
}

#[test]
fn a_directory_swapped_during_the_pass_ends_it_without_an_unlink() {
    let root = tempfile::tempdir().unwrap();
    let dir = gate_dir(root.path());
    log(&dir, "a.log", 3 * DAY, "a");
    log(&dir, "b.log", 3 * DAY, "b");
    let moved = root.path().join(".aethyme/logs/gates.moved");
    let swap_dir = dir.clone();
    let mut swapped = false;
    // The pacer's permission is asked right before the identity check: replace
    // the directory with another one, as a racing writer would.
    let mut before = |_: Option<Instant>| {
        if !swapped {
            swapped = true;
            std::fs::rename(&swap_dir, &moved).unwrap();
            std::fs::create_dir(&swap_dir).unwrap();
            log(&swap_dir, "a.log", 3 * DAY, "other");
            log(&swap_dir, "b.log", 3 * DAY, "other");
        }
        true
    };

    let pass = prune_with(
        root.path(),
        &ReferencedLogs::new(),
        Limits::DEFAULT,
        &mut before,
    );

    assert_eq!(pass.removed, 0);
    assert_eq!(pass.dir_changed, 1);
    assert!(pass.capped);
    assert!(dir.join("a.log").exists() && dir.join("b.log").exists());
}

#[test]
fn a_pass_is_not_due_within_the_hour() {
    let now = 10_000_000_000;
    assert!(not_due(Some(now - 59 * 60 * 1000), now));
    assert!(!not_due(Some(now - 61 * 60 * 1000), now));
    assert!(!not_due(None, now));
}

pub(crate) fn open_broker() -> (
    tempfile::TempDir,
    crate::test_storage::TestStorage,
    std::path::PathBuf,
    crate::Broker,
) {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["commit", "-q", "--allow-empty", "-m", "x"],
    ] {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(&root)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .unwrap();
        assert!(status.success());
    }
    let storage = crate::test_storage::TestStorage::new();
    let broker = storage.open(&root).unwrap();
    (owner, storage, root, broker)
}

pub(crate) fn register(broker: &mut crate::Broker, root: &Path, branch: &str) -> i64 {
    broker
        .store()
        .register_session(&crate::NewSession {
            worktree_path: root
                .with_file_name(branch.replace('/', "-"))
                .to_string_lossy()
                .into_owned(),
            branch: branch.into(),
            origin: crate::SessionOrigin::Adopted,
            task: None,
            diff_base: None,
            adoption_base: None,
            adopted_head: None,
            repository_contract: None,
            pid: None,
            command: None,
            log_path: None,
            agent_identity: None,
        })
        .unwrap()
        .id
}

fn insert_row(broker: &crate::Broker, dir: &Path, name: &str, session: Option<i64>, age_days: i64) {
    let created_at = crate::clock::epoch_ms() - age_days * 86_400_000;
    broker
        .store_ref()
        .connection()
        .execute(
            "INSERT INTO gate_results (gate_name, tree_hash, definition_hash, status,
                                       log_path, session_id, created_at)
             VALUES ('g', 't', 'd', 'pass', ?1, ?2, ?3)",
            rusqlite::params![dir.join(name).to_string_lossy(), session, created_at],
        )
        .unwrap();
}

#[test]
fn a_log_any_row_names_stays_and_only_an_orphan_goes() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let open = register(&mut broker, &root, "agent/open");
    let closed = register(&mut broker, &root, "agent/closed");
    broker
        .store_ref()
        .connection()
        .execute(
            "UPDATE sessions SET cleanup_state = 'closed' WHERE id = ?1",
            [closed],
        )
        .unwrap();
    let dir = gate_dir(&root);
    let by_open = log(&dir, "open.log", 5 * DAY, "o");
    let by_old_closed = log(&dir, "old-closed.fail-1.log", 40 * DAY, "c");
    let by_sessionless = log(&dir, "sessionless.log", 5 * DAY, "s");
    let orphan = log(&dir, "orphan.log", 5 * DAY, "u");
    insert_row(&broker, &dir, "open.log", Some(open), 5);
    insert_row(&broker, &dir, "old-closed.fail-1.log", Some(closed), 40);
    insert_row(&broker, &dir, "sessionless.log", None, 5);

    let pass = broker.run_gate_log_retention_lane().expect("due");

    assert!(by_open.exists(), "an open session's log stays");
    assert!(
        by_old_closed.exists(),
        "a log an old row of a closed session names stays until gc plan ages the row"
    );
    assert!(by_sessionless.exists());
    assert!(!orphan.exists(), "a log no row names goes");
    assert_eq!((pass.removed, pass.kept_referenced), (1, 3), "{pass:?}");
    assert!(
        broker
            .store_ref()
            .meta_get(LAST_PASS_KEY)
            .unwrap()
            .is_some()
    );
    assert_eq!(broker.run_gate_log_retention_lane(), None, "not due again");
}

#[test]
fn unreadable_rows_remove_nothing_and_leave_the_pass_due() {
    let (_owner, _storage, root, broker) = open_broker();
    let dir = gate_dir(&root);
    let orphan = log(&dir, "orphan.log", 5 * DAY, "u");
    broker
        .store_ref()
        .connection()
        .execute("ALTER TABLE gate_results RENAME TO gate_results_gone", [])
        .unwrap();

    assert_eq!(broker.run_gate_log_retention_lane(), None);

    assert!(orphan.exists(), "unknown references keep every log");
    assert_eq!(broker.store_ref().meta_get(LAST_PASS_KEY).unwrap(), None);
}

#[test]
fn a_capped_pass_does_not_record_the_hour() {
    let (_owner, _storage, root, broker) = open_broker();
    let dir = gate_dir(&root);
    log(&dir, "a.log", 5 * DAY, "a");
    log(&dir, "b.log", 5 * DAY, "b");
    let limits = Limits {
        remove: 1,
        ..Limits::DEFAULT
    };

    let pass = broker
        .run_gate_log_retention_lane_with(limits)
        .expect("due");

    assert!(pass.capped);
    assert_eq!(broker.store_ref().meta_get(LAST_PASS_KEY).unwrap(), None);
    let finished = broker.run_gate_log_retention_lane().expect("still due");
    assert!(!finished.capped);
    assert!(
        broker
            .store_ref()
            .meta_get(LAST_PASS_KEY)
            .unwrap()
            .is_some()
    );
}
