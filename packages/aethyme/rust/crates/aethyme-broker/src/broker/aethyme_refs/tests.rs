use super::*;

use std::process::Command;

const DAY_MS: i64 = 86_400_000;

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

fn ref_exists(root: &Path, name: &str) -> bool {
    Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", name])
        .current_dir(root)
        .output()
        .unwrap()
        .status
        .success()
}

struct Fixture {
    _owner: tempfile::TempDir,
    _storage: crate::test_storage::TestStorage,
    root: PathBuf,
    broker: crate::Broker,
}

fn fixture() -> Fixture {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n").unwrap();
    std::fs::write(root.join("base.txt"), "base\n").unwrap();
    git(&root, &["add", ".gitignore", "base.txt"]);
    git(&root, &["commit", "-qm", "fixture"]);
    aethyme_testkit::ensure_origin(&root);
    git(&root, &["remote", "set-head", "origin", "main"]);
    let storage = crate::test_storage::TestStorage::new();
    let broker = storage.open(&root).unwrap();
    Fixture {
        _owner: owner,
        _storage: storage,
        root,
        broker,
    }
}

/// How a session's row reads.
#[derive(Clone, Copy)]
enum State {
    Open,
    Closed { days_ago: Option<i64> },
    Cleaned { days_ago: Option<i64> },
}

impl Fixture {
    fn session(&mut self, label: &str) -> crate::Session {
        self.broker.start_worktree(label, None).unwrap()
    }

    /// Put the session's row in `state`; the closed and cleaned times are
    /// `days_ago` days old (`None`: not recorded).
    fn set_state(&self, id: i64, state: State) {
        let now = crate::clock::epoch_ms();
        let at = |days: Option<i64>| days.map(|days| now - days * DAY_MS);
        let (status, cleanup_state, closed, cleaned) = match state {
            State::Open => ("active", "open", None, None),
            State::Closed { days_ago } => ("exited", "closed", at(days_ago), None),
            State::Cleaned { days_ago } => ("cleaned", "cleaned", at(days_ago), at(days_ago)),
        };
        self.broker
            .store_ref()
            .connection()
            .execute(
                "UPDATE sessions SET status = ?1, cleanup_state = ?2, closed_at = ?3,
                     cleanup_completed_at = ?4 WHERE id = ?5",
                rusqlite::params![status, cleanup_state, closed, cleaned, id],
            )
            .unwrap();
    }

    /// The session's checkout is not where its row says.
    fn move_checkout_away(&self, id: i64) {
        self.broker
            .store_ref()
            .connection()
            .execute(
                "UPDATE sessions SET worktree_path = ?1 WHERE id = ?2",
                rusqlite::params![
                    self.root
                        .parent()
                        .unwrap()
                        .join(format!("gone-{id}"))
                        .to_string_lossy(),
                    id
                ],
            )
            .unwrap();
    }

    fn head(&self) -> String {
        git(&self.root, &["rev-parse", "HEAD"])
    }

    fn commit(&self, name: &str) -> String {
        git(&self.root, &["commit", "-q", "--allow-empty", "-m", name]);
        self.head()
    }

    /// An empty commit whose committer date is `days_ago` days old.
    fn commit_aged(&self, name: &str, days_ago: i64) -> String {
        let date = format!(
            "{} +0000",
            crate::clock::epoch_ms() / 1000 - days_ago * 86_400
        );
        let output = Command::new("git")
            .args(["commit", "-q", "--allow-empty", "-m", name])
            .current_dir(&self.root)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .output()
            .unwrap();
        assert!(output.status.success());
        self.head()
    }

    /// A pass whose clock reads `days` days later than the wall clock.
    fn pass_later(&self, days: i64) -> AethymeRefsReport {
        self.pass(Limits {
            now_ms: Some(crate::clock::epoch_ms() + days * DAY_MS),
            ..Limits::PRODUCTION
        })
    }

    fn set_ref(&self, name: &str, oid: &str) {
        git(&self.root, &["update-ref", name, oid]);
    }

    fn exists(&self, name: &str) -> bool {
        ref_exists(&self.root, name)
    }

    fn pass(&self, limits: Limits) -> AethymeRefsReport {
        self.broker
            .expire_aethyme_refs_with(limits, Instant::now() + Duration::from_secs(120))
            .0
    }
}

fn snapshot_ref(id: i64) -> String {
    format!("{SNAPSHOT_PREFIX}{id}")
}

fn kept(report: &AethymeRefsReport, key: &str) -> u64 {
    report.rule.kept_by_reason.get(key).copied().unwrap_or(0)
}

#[test]
fn an_open_or_parked_sessions_snapshot_never_expires_even_when_old() {
    let mut fixture = fixture();
    let open = fixture.session("open");
    // An open session with a close time long ago (a reopened or parked one).
    fixture
        .broker
        .store_ref()
        .connection()
        .execute(
            "UPDATE sessions SET closed_at = ?1 WHERE id = ?2",
            rusqlite::params![crate::clock::epoch_ms() - 90 * DAY_MS, open.id],
        )
        .unwrap();
    fixture.move_checkout_away(open.id);
    let head = fixture.head();
    fixture.set_ref(&snapshot_ref(open.id), &head);

    let report = fixture.pass(Limits::PRODUCTION);

    assert!(fixture.exists(&snapshot_ref(open.id)), "{report:?}");
    assert_eq!(kept(&report, "snapshot_session_open"), 1, "{report:?}");
    assert_eq!(report.rule.removed, 0, "{report:?}");
}

/// Phase 4 meets phase 3: the snapshot of a session parked with unsaved work
/// is the only copy of that work. However old the clock reads, it stays while
/// the session is open (and restores the checkout), and starts its 30 days
/// only once the session is closed.
#[test]
fn a_dirty_parked_sessions_snapshot_survives_the_expiry_pass_while_the_session_is_open() {
    let mut fixture = fixture();
    let session = fixture.session("parked dirty");
    let tree = PathBuf::from(&session.worktree_path);
    std::fs::write(tree.join("unsaved.txt"), "edits only the snapshot holds\n").unwrap();
    fixture.broker.park_dirty_for_test(session.id);
    let snapshot = snapshot_ref(session.id);
    assert!(fixture.exists(&snapshot));
    assert!(!tree.exists());

    let report = fixture.pass_later(400);
    assert!(fixture.exists(&snapshot), "{report:?}");
    assert_eq!(kept(&report, "snapshot_session_open"), 1, "{report:?}");
    assert_eq!(report.rule.removed, 0, "{report:?}");

    // Closed, the checkout still absent: the 30 days start now.
    fixture.set_state(session.id, State::Closed { days_ago: Some(0) });
    let report = fixture.pass_later(29);
    assert!(fixture.exists(&snapshot), "{report:?}");
    let report = fixture.pass_later(31);
    assert!(!fixture.exists(&snapshot), "{report:?}");
}

#[test]
fn a_closed_sessions_snapshot_keeps_while_its_checkout_exists_and_goes_when_both_conditions_hold() {
    let mut fixture = fixture();
    let session = fixture.session("closed");
    let young = fixture.session("young");
    let old_commit = fixture.commit_aged("old snapshot", 40);
    let young_commit = fixture.commit_aged("young snapshot", 5);
    fixture.set_state(session.id, State::Closed { days_ago: Some(40) });
    fixture.set_state(young.id, State::Closed { days_ago: Some(5) });
    fixture.move_checkout_away(young.id);
    fixture.set_ref(&snapshot_ref(session.id), &old_commit);
    fixture.set_ref(&snapshot_ref(young.id), &young_commit);

    // The checkout folder of the old one is still there.
    let report = fixture.pass(Limits::PRODUCTION);
    assert!(fixture.exists(&snapshot_ref(session.id)), "{report:?}");
    assert_eq!(kept(&report, "snapshot_checkout_exists"), 1, "{report:?}");
    // The young one's checkout is gone but 30 days have not passed.
    assert!(fixture.exists(&snapshot_ref(young.id)), "{report:?}");
    assert_eq!(kept(&report, "snapshot_young"), 1, "{report:?}");

    // Once the folder is gone too, the old snapshot expires.
    fixture.move_checkout_away(session.id);
    let report = fixture.pass(Limits::PRODUCTION);
    assert!(!fixture.exists(&snapshot_ref(session.id)), "{report:?}");
    assert!(fixture.exists(&snapshot_ref(young.id)));
    assert_eq!(
        report.removed_by_kind.get("snapshot"),
        Some(&1),
        "{report:?}"
    );
}

#[test]
fn a_snapshot_of_a_session_the_broker_does_not_record_is_kept() {
    let fixture = fixture();
    let head = fixture.head();
    fixture.set_ref(&snapshot_ref(987_654), &head);

    let report = fixture.pass(Limits::PRODUCTION);

    assert!(fixture.exists(&snapshot_ref(987_654)), "{report:?}");
    assert_eq!(kept(&report, "snapshot_session_unknown"), 1, "{report:?}");
}

#[test]
fn a_ref_that_moved_since_it_was_read_survives_the_batch() {
    let fixture = fixture();
    let first = fixture.head();
    let second = fixture.commit("second");
    let (a, b) = ("refs/aethyme/retired/1/a", "refs/aethyme/retired/1/b");
    fixture.set_ref(a, &first);
    fixture.set_ref(b, &first);
    let read = |name: &str| RefEntry {
        name: name.to_string(),
        oid: first.clone(),
        kind: Kind::Retired,
        created_ms: None,
    };
    let (entry_a, entry_b) = (read(a), read(b));
    // A concurrent writer moves `b` after the listing.
    fixture.set_ref(b, &second);

    let (removed, refused) = delete_refs(
        &fixture.root,
        &[&entry_a, &entry_b],
        Instant::now() + Duration::from_secs(60),
    );

    assert_eq!(removed, vec![a.to_string()]);
    assert_eq!(refused, 1);
    assert!(!fixture.exists(a));
    assert_eq!(git(&fixture.root, &["rev-parse", b]), second);
}

#[test]
fn batches_are_paced_and_the_cursor_resumes_the_migration() {
    let mut fixture = fixture();
    let session = fixture.session("cleaned");
    fixture.set_state(session.id, State::Cleaned { days_ago: Some(40) });
    for index in 0..5 {
        let oid = fixture.commit(&format!("pin {index}"));
        fixture.set_ref(&format!("{RETIRED_PREFIX}{}/{oid}", session.id), &oid);
    }
    let limits = Limits {
        batch_refs: 2,
        refs_per_pass: 3,
        ..Limits::PRODUCTION
    };

    let first = fixture.pass(limits);

    assert_eq!(first.rule.removed, 3, "{first:?}");
    assert_eq!(first.batches, 2, "two gated transactions: {first:?}");
    assert!(first.migrating, "the cursor shows more to do: {first:?}");
    assert!(first.cursor.refs_after.is_some(), "{first:?}");
    assert!(
        fixture
            .broker
            .store_ref()
            .meta_get(CURSOR_KEY)
            .unwrap()
            .is_some(),
        "the cursor is durable"
    );
    let left = git(
        &fixture.root,
        &["for-each-ref", "--format=%(refname)", RETIRED_PREFIX],
    );
    assert_eq!(left.lines().count(), 2, "{left}");

    let second = fixture.pass(limits);

    assert_eq!(second.rule.removed, 2, "{second:?}");
    assert!(!second.migrating, "the lap finished: {second:?}");
    assert_eq!(
        git(
            &fixture.root,
            &["for-each-ref", "--format=%(refname)", RETIRED_PREFIX]
        ),
        ""
    );
}

#[test]
fn pack_refs_runs_after_a_pass_that_removed_refs() {
    let mut fixture = fixture();
    let gone = fixture.session("gone");
    let open = fixture.session("open");
    fixture.set_state(gone.id, State::Cleaned { days_ago: Some(40) });
    let head = fixture.head();
    let doomed = format!("{RETIRED_PREFIX}{}/{head}", gone.id);
    fixture.set_ref(&doomed, &head);
    fixture.set_ref(&snapshot_ref(open.id), &head);
    let loose = fixture
        .root
        .join(".git/refs/aethyme/snapshots")
        .join(open.id.to_string());
    assert!(loose.is_file(), "the kept ref starts loose");

    let report = fixture.pass(Limits::PRODUCTION);

    assert_eq!(report.pack_refs, Some(true), "{report:?}");
    assert!(!fixture.exists(&doomed));
    assert!(fixture.exists(&snapshot_ref(open.id)));
    assert!(!loose.exists(), "the kept ref is packed now");
    let packed = std::fs::read_to_string(fixture.root.join(".git/packed-refs")).unwrap();
    assert!(packed.contains(&snapshot_ref(open.id)), "{packed}");

    // Nothing removed: no pack-refs.
    let idle = fixture.pass(Limits::PRODUCTION);
    assert_eq!(idle.pack_refs, None, "{idle:?}");
}

#[test]
fn retired_refs_expire_thirty_days_after_the_session_was_cleaned() {
    let mut fixture = fixture();
    let old = fixture.session("old");
    let recent = fixture.session("recent");
    let closed = fixture.session("closed");
    fixture.set_state(old.id, State::Cleaned { days_ago: Some(31) });
    fixture.set_state(recent.id, State::Cleaned { days_ago: Some(29) });
    fixture.set_state(closed.id, State::Closed { days_ago: Some(60) });
    let head = fixture.head();
    for id in [old.id, recent.id, closed.id] {
        fixture.set_ref(&format!("{RETIRED_PREFIX}{id}/{head}"), &head);
    }

    let report = fixture.pass(Limits::PRODUCTION);

    assert!(!fixture.exists(&format!("{RETIRED_PREFIX}{}/{head}", old.id)));
    assert!(fixture.exists(&format!("{RETIRED_PREFIX}{}/{head}", recent.id)));
    assert!(fixture.exists(&format!("{RETIRED_PREFIX}{}/{head}", closed.id)));
    assert_eq!(kept(&report, "retired_young"), 1, "{report:?}");
    assert_eq!(
        kept(&report, "retired_session_not_cleaned"),
        1,
        "{report:?}"
    );
}

#[test]
fn orphan_prerequisite_refs_go_only_when_the_session_is_cleaned_and_old_enough() {
    let mut fixture = fixture();
    let old = fixture.session("old");
    let young = fixture.session("young");
    let open = fixture.session("open");
    let undated_cleaned = fixture.session("undated cleaned");
    let undated_closed = fixture.session("undated closed");
    fixture.set_state(old.id, State::Cleaned { days_ago: Some(40) });
    fixture.set_state(young.id, State::Cleaned { days_ago: Some(5) });
    fixture.set_state(open.id, State::Open);
    fixture.set_state(undated_cleaned.id, State::Cleaned { days_ago: None });
    fixture.set_state(undated_closed.id, State::Closed { days_ago: None });
    let head = fixture.head();
    let name = |id: i64| format!("{PREREQUISITE_PREFIX}{id}/digest/target/0");
    for id in [
        old.id,
        young.id,
        open.id,
        undated_cleaned.id,
        undated_closed.id,
    ] {
        fixture.set_ref(&name(id), &head);
    }

    let report = fixture.pass(Limits::PRODUCTION);

    assert!(!fixture.exists(&name(old.id)), "{report:?}");
    for id in [young.id, open.id, undated_closed.id, undated_cleaned.id] {
        assert!(fixture.exists(&name(id)), "{id}: {report:?}");
    }
    assert_eq!(
        kept(&report, "recovery_prerequisite_young"),
        1,
        "{report:?}"
    );
    assert_eq!(
        kept(&report, "recovery_prerequisite_session_open"),
        1,
        "{report:?}"
    );
    assert_eq!(
        kept(&report, "recovery_prerequisite_age_unknown"),
        2,
        "{report:?}"
    );
}

#[test]
fn a_prerequisite_ref_whose_archive_directory_exists_is_not_an_orphan() {
    let mut fixture = fixture();
    let session = fixture.session("with archive directory");
    fixture.set_state(session.id, State::Cleaned { days_ago: Some(90) });
    let head = fixture.head();
    let name = format!("{PREREQUISITE_PREFIX}{}/digest/target/0", session.id);
    fixture.set_ref(&name, &head);
    let archive = fixture
        .broker
        .recovery_archive_root()
        .unwrap()
        .join(format!("{}-unrecognised", session.id));
    std::fs::create_dir_all(&archive).unwrap();

    let report = fixture.pass(Limits::PRODUCTION);

    assert!(fixture.exists(&name), "{report:?}");
    assert_eq!(
        kept(&report, "recovery_prerequisite_archive_present"),
        1,
        "{report:?}"
    );
}

fn tombstone_note() -> String {
    format!("{}\nretired for the test\n", tombstone::TOMBSTONE_HEADER)
}

#[test]
fn a_tombstone_expires_thirty_days_after_the_cleaned_time_or_once_nothing_it_names_is_left() {
    let mut fixture = fixture();
    let old = fixture.session("old tombstone");
    let young_with_snapshot = fixture.session("young with snapshot");
    let young_bare = fixture.session("young without snapshot");
    let young_open_archive = fixture.session("young with archive");
    let head = fixture.head();
    let mut paths = Vec::new();
    for (session, days) in [
        (&old, 40),
        (&young_with_snapshot, 3),
        (&young_bare, 5),
        (&young_open_archive, 3),
    ] {
        fixture.set_state(
            session.id,
            State::Cleaned {
                days_ago: Some(days),
            },
        );
        let path = Path::new(&session.worktree_path).to_path_buf();
        // The checkout is gone; its tombstone is what stands there.
        let _ = std::process::Command::new("git")
            .args(["worktree", "remove", "--force", path.to_str().unwrap()])
            .current_dir(&fixture.root)
            .output();
        let _ = std::fs::remove_dir_all(&path);
        let note = if session.id == young_open_archive.id {
            let archive = fixture.root.join("an-archive-that-is-there");
            std::fs::create_dir_all(&archive).unwrap();
            std::fs::write(archive.join("manifest.json"), "{}").unwrap();
            format!("{}archive: {}\n", tombstone_note(), archive.display())
        } else {
            tombstone_note()
        };
        tombstone::write_tombstone_note(&path, &note).unwrap();
        paths.push(path);
    }
    fixture.set_ref(&snapshot_ref(young_with_snapshot.id), &head);
    fixture.set_ref(&snapshot_ref(young_open_archive.id), &head);

    let report = fixture.pass(Limits::PRODUCTION);

    assert!(!paths[0].exists(), "30 days after cleaned: {report:?}");
    assert!(paths[1].exists(), "its snapshot is still there");
    assert!(!paths[2].exists(), "no archive and no snapshot: {report:?}");
    assert!(paths[3].exists(), "the archive it names is still there");
    assert_eq!(
        report.removed_by_kind.get("tombstone"),
        Some(&2),
        "{report:?}"
    );
    assert_eq!(kept(&report, "tombstone_snapshot_present"), 1, "{report:?}");
    assert_eq!(kept(&report, "tombstone_archive_present"), 1, "{report:?}");
}

/// A closed session holding a commit and an uncommitted file, archived.
fn archived_session(
    fixture: &mut Fixture,
    label: &str,
) -> (crate::Session, crate::cleanup_resolve::OwnedRecoveryArchive) {
    let session = fixture.session(label);
    let tree = PathBuf::from(&session.worktree_path);
    std::fs::write(tree.join("unique.txt"), format!("{label}\n")).unwrap();
    git(&tree, &["add", "unique.txt"]);
    git(&tree, &["commit", "-qm", "unique session content"]);
    std::fs::write(tree.join("uncommitted.txt"), "work\n").unwrap();
    fixture
        .broker
        .close_abandoning_unpushed(session.id, "archive fixture")
        .unwrap();
    let plan = fixture
        .broker
        .cleanup_resolve_retirement_plan(session.id, false)
        .unwrap();
    let outcome = fixture
        .broker
        .cleanup_resolve_retirement_apply(session.id, &plan.digest, false)
        .unwrap();
    assert!(outcome.worktree_removed, "{outcome:?}");
    let archive = fixture
        .broker
        .owned_recovery_archive(&outcome.archive)
        .unwrap();
    assert!(!archive.prerequisite_refs.is_empty());
    (session, archive)
}

#[test]
fn an_archive_older_than_thirty_days_goes_with_its_prerequisite_refs_and_one_of_an_open_session_stays()
 {
    let mut fixture = fixture();
    let (_expired, expiring) = archived_session(&mut fixture, "expiring archive");
    let (held, holding) = archived_session(&mut fixture, "held archive");
    // Its session is open again (a reuse): the archive must stay.
    fixture.set_state(held.id, State::Open);

    let (report, _) = fixture.broker.expire_aethyme_refs_with(
        Limits {
            now_ms: Some(crate::clock::epoch_ms() + 40 * DAY_MS),
            ..Limits::PRODUCTION
        },
        Instant::now() + Duration::from_secs(300),
    );

    assert!(!expiring.path.exists(), "{report:?}");
    for pin in &expiring.prerequisite_refs {
        assert!(!fixture.exists(&pin.ref_name), "{report:?}");
    }
    assert!(holding.path.exists(), "{report:?}");
    for pin in &holding.prerequisite_refs {
        assert!(fixture.exists(&pin.ref_name), "{report:?}");
    }
    assert_eq!(
        report.removed_by_kind.get("archive"),
        Some(&1),
        "{report:?}"
    );
    assert_eq!(kept(&report, "archive_session_open"), 1, "{report:?}");
    assert_eq!(report.pack_refs, Some(true), "{report:?}");
}

#[test]
fn the_rule_is_off_when_stale_git_litter_pruning_is_off_and_runs_in_the_lane_otherwise() {
    let mut fixture = fixture();
    let session = fixture.session("cleaned");
    fixture.set_state(session.id, State::Cleaned { days_ago: Some(40) });
    let head = fixture.head();
    let name = format!("{RETIRED_PREFIX}{}/{head}", session.id);
    fixture.set_ref(&name, &head);
    std::fs::create_dir_all(fixture.root.join(".aethyme")).unwrap();
    std::fs::write(
        fixture.root.join(".aethyme/config.toml"),
        "[cleanup]\nprune_stale_git_litter = false\n",
    )
    .unwrap();

    assert!(fixture.broker.run_ref_backlog_lane().is_none());
    assert!(fixture.exists(&name), "the rule is off");

    std::fs::write(
        fixture.root.join(".aethyme/config.toml"),
        "[cleanup]\nprune_stale_git_litter = true\n",
    )
    .unwrap();
    let summary = fixture.broker.run_ref_backlog_lane().expect("a pass runs");

    assert!(!fixture.exists(&name), "{summary:?}");
    assert_eq!(summary.aethyme_refs.rule.removed, 1, "{summary:?}");
    assert!(
        fixture
            .broker
            .store_ref()
            .meta_get(DUE_KEY)
            .unwrap()
            .is_some(),
        "the rule is scheduled"
    );
}

#[test]
fn a_snapshot_taken_at_retirement_of_a_long_closed_session_keeps_it_and_its_tombstone_for_thirty_days()
 {
    let mut fixture = fixture();
    let session = fixture.session("closed long ago");
    let path = Path::new(&session.worktree_path).to_path_buf();
    let _ = Command::new("git")
        .args(["worktree", "remove", "--force", path.to_str().unwrap()])
        .current_dir(&fixture.root)
        .output();
    let _ = std::fs::remove_dir_all(&path);
    tombstone::write_tombstone_note(&path, &tombstone_note()).unwrap();
    // Closed 60 days ago, retired (cleaned) and snapshotted now.
    fixture.set_state(session.id, State::Cleaned { days_ago: Some(60) });
    fixture
        .broker
        .store_ref()
        .connection()
        .execute(
            "UPDATE sessions SET cleanup_completed_at = ?1 WHERE id = ?2",
            rusqlite::params![crate::clock::epoch_ms(), session.id],
        )
        .unwrap();
    let head = fixture.head();
    fixture.set_ref(&snapshot_ref(session.id), &head);

    let report = fixture.pass_later(0);
    assert!(fixture.exists(&snapshot_ref(session.id)), "{report:?}");
    assert!(path.exists(), "{report:?}");
    assert_eq!(kept(&report, "snapshot_young"), 1, "{report:?}");

    // Even a day before the snapshot is 30 days old.
    let report = fixture.pass_later(29);
    assert!(fixture.exists(&snapshot_ref(session.id)), "{report:?}");
    assert!(path.exists(), "{report:?}");

    // 31 days after the snapshot both go.
    let report = fixture.pass_later(31);
    assert!(!fixture.exists(&snapshot_ref(session.id)), "{report:?}");
    assert!(!path.exists(), "{report:?}");
}

#[test]
fn a_bound_root_that_cannot_be_read_keeps_every_prerequisite_ref() {
    let mut fixture = fixture();
    let session = fixture.session("orphan candidate");
    fixture.set_state(session.id, State::Cleaned { days_ago: Some(90) });
    let head = fixture.head();
    let name = format!("{PREREQUISITE_PREFIX}{}/digest/target/0", session.id);
    fixture.set_ref(&name, &head);
    // A storage root that received archives and is away (an ejected volume).
    let host_state = fixture._storage.host_state_dir();
    std::fs::create_dir_all(&host_state).unwrap();
    let storage = fixture.root.with_file_name("storage-root");
    std::fs::create_dir_all(&storage).unwrap();
    std::fs::write(
        storage.join(crate::storage_ledger::STORAGE_ROOT_MARKER),
        "adopted\n",
    )
    .unwrap();
    crate::storage_ledger::check::register_root(
        &host_state,
        &storage,
        crate::storage_ledger::RootKind::Storage,
        None,
    );
    crate::storage_ledger::placement::record_archive_storage_root(&host_state, &storage).unwrap();
    std::fs::rename(&storage, storage.with_file_name("storage-away")).unwrap();
    assert!(fixture.broker.archive_directory_sessions().is_none());

    let report = fixture.pass(Limits::PRODUCTION);

    assert!(fixture.exists(&name), "{report:?}");
    assert_eq!(
        kept(&report, "recovery_prerequisite_archive_listing_incomplete"),
        1,
        "{report:?}"
    );
}

/// A repository bound to a worktree pool whose directory has been renamed
/// away (an ejected volume, a moved folder): archives may be in it, so the
/// listing is incomplete and every prerequisite ref is kept.
#[test]
fn a_bound_pool_whose_directory_was_renamed_away_keeps_every_prerequisite_ref() {
    use crate::store::repository_binding::RepositoryWorktreeBindingState as Binding;
    let mut fixture = fixture();
    let session = fixture.session("pool renamed away");
    fixture.set_state(session.id, State::Cleaned { days_ago: Some(90) });
    let head = fixture.head();
    let name = format!("{PREREQUISITE_PREFIX}{}/digest/target/0", session.id);
    fixture.set_ref(&name, &head);
    let binding = fixture
        .broker
        .store_ref()
        .repository_worktree_binding()
        .unwrap();
    assert_eq!(binding.state, Binding::Bound, "{binding:?}");
    let pool = fixture
        .broker
        .validate_bound_repository_worktree_root()
        .unwrap()
        .expect("a bound pool");
    // With the pool in place its (empty) archive listing is complete.
    assert!(fixture.broker.archive_directory_sessions().is_some());
    std::fs::rename(&pool, pool.with_file_name("pool-renamed-away")).unwrap();

    assert!(fixture.broker.archive_directory_sessions().is_none());
    let report = fixture.pass(Limits::PRODUCTION);

    assert!(fixture.exists(&name), "{report:?}");
    assert_eq!(
        kept(&report, "recovery_prerequisite_archive_listing_incomplete"),
        1,
        "{report:?}"
    );
}
