use super::*;
use std::time::{Duration, SystemTime};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn gate_dir(root: &Path) -> std::path::PathBuf {
    let dir = root.join(GATE_LOG_DIR);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn log(dir: &Path, name: &str, age: Duration, body: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(SystemTime::now() - age).unwrap();
    path
}

fn prune_now(root: &Path, referenced: &ReferencedLogs) -> GateLogPass {
    prune(
        root,
        referenced,
        SystemTime::now(),
        MAX_AGE,
        EXAMINE_CAP,
        REMOVE_CAP,
    )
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
    assert_eq!(pass, GateLogPass::default());
}

#[test]
fn a_pass_removes_at_most_the_cap_and_says_it_stopped() {
    let root = tempfile::tempdir().unwrap();
    let dir = gate_dir(root.path());
    for index in 0..5 {
        log(&dir, &format!("{index}.log"), 3 * DAY, "x");
    }

    let pass = prune(
        root.path(),
        &ReferencedLogs::new(),
        SystemTime::now(),
        MAX_AGE,
        EXAMINE_CAP,
        2,
    );

    assert_eq!(pass.removed, 2);
    assert!(pass.capped);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
}

#[test]
fn a_pass_is_not_due_within_the_hour() {
    let now = 10_000_000_000;
    assert!(not_due(Some(now - 59 * 60 * 1000), now));
    assert!(!not_due(Some(now - 61 * 60 * 1000), now));
    assert!(!not_due(None, now));
}

fn open_broker() -> (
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

#[test]
fn the_lane_keeps_logs_of_open_sessions_and_recent_rows_and_records_the_pass() {
    let (_owner, _storage, root, mut broker) = open_broker();
    let session = broker
        .store()
        .register_session(&crate::NewSession {
            worktree_path: root.with_file_name("w").to_string_lossy().into_owned(),
            branch: "agent/x".into(),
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
        .id;
    let dir = gate_dir(&root);
    let open = log(&dir, "open.log", 5 * DAY, "o");
    let recent_row = log(&dir, "recent-row.log", 5 * DAY, "r");
    let unnamed = log(&dir, "unnamed.log", 5 * DAY, "u");
    let old_row = log(&dir, "old-row.log", 5 * DAY, "d");
    let now = crate::clock::epoch_ms();
    let insert = |name: &str, session: Option<i64>, created_at: i64| {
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
    };
    insert("open.log", Some(session), now - 5 * 86_400_000);
    insert("recent-row.log", None, now - 60_000);
    insert("old-row.log", None, now - 5 * 86_400_000);

    let pass = broker.run_gate_log_retention_lane().expect("due");

    assert!(open.exists(), "an open session's log stays");
    assert!(recent_row.exists(), "a log a fresh row names stays");
    assert!(!unnamed.exists());
    assert!(!old_row.exists());
    assert_eq!((pass.removed, pass.kept_referenced), (2, 2), "{pass:?}");
    assert!(
        broker
            .store_ref()
            .meta_get(LAST_PASS_KEY)
            .unwrap()
            .is_some()
    );
    assert_eq!(broker.run_gate_log_retention_lane(), None, "not due again");
}
