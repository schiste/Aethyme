//! Repositories, sessions and checkouts more than one topic starts from.

use super::*;

pub(super) fn classify(
    root: &Path,
    relative: &str,
    policy: &AutoCleanupPolicy,
) -> Result<(), String> {
    classify_ignored(root, relative, policy)
}

pub(super) fn touch(root: &Path, relative: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "x").unwrap();
}

#[cfg(unix)]
pub(super) fn git(root: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    let git_keys = std::env::vars_os()
        .map(|(key, _)| key)
        .chain(command.get_envs().map(|(key, _)| key.to_os_string()))
        .filter(|key| key.to_string_lossy().starts_with("GIT_"))
        .collect::<Vec<_>>();
    for key in git_keys {
        command.env_remove(key);
    }
    let output = command.args(args).current_dir(root).output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
pub(super) fn retirement_fixture() -> (
    tempfile::TempDir,
    crate::test_storage::TestStorage,
    crate::Broker,
    crate::Session,
) {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Auto cleanup test"]);
    git(
        &root,
        &["config", "user.email", "auto-cleanup@example.invalid"],
    );
    git(&root, &["commit", "--allow-empty", "-qm", "fixture"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nsession_abandoned_after_hours = 72\n",
    )
    .unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    let session = broker.start_worktree("retirement fixture", None).unwrap();
    (owner, storage, broker, session)
}

/// `count` closed spawned checkouts with no checkout cleanup request, and
/// a complete path index.
#[cfg(unix)]
pub(super) fn closed_priority_fixture(
    count: usize,
) -> (
    tempfile::TempDir,
    crate::test_storage::TestStorage,
    crate::Broker,
    Vec<crate::Session>,
) {
    let (owner, storage, mut broker, first) = retirement_fixture();
    let mut sessions = vec![first];
    for index in 1..count {
        sessions.push(
            broker
                .start_worktree(&format!("priority fixture {index}"), None)
                .unwrap(),
        );
    }
    for session in &sessions {
        broker
            .close_abandoning_unpushed(session.id, "priority fixture")
            .unwrap();
    }
    broker
        .store()
        .connection()
        .execute("DELETE FROM closed_checkout_cleanup_requests", [])
        .unwrap();
    while !broker
        .refresh_cleanup_cohort_aliases(None)
        .unwrap()
        .unwrap()
        .complete
    {}
    (owner, storage, broker, sessions)
}

#[cfg(unix)]
pub(super) fn age_open_session(broker: &mut crate::Broker, session: &crate::Session) {
    let db_path = broker.store().db_path().to_path_buf();
    let connection = rusqlite::Connection::open(db_path).unwrap();
    let old = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
        - 80 * 60 * 60 * 1_000;
    let missing_worktree = PathBuf::from(&session.worktree_path)
        .with_file_name(format!("missing-retirement-worktree-{}", session.id))
        .to_string_lossy()
        .into_owned();
    connection
        .execute(
            "UPDATE sessions SET created_at = ?1, updated_at = ?1,
                 last_activity_at = ?1, worktree_path = ?2 WHERE id = ?3",
            rusqlite::params![old, missing_worktree, session.id],
        )
        .unwrap();
}

/// A repository whose default branch is on a local `origin`, with the
/// default 24-hour landed window, a 72-hour abandonment window and no
/// closed-checkout grace, so one pass can close and remove.
#[cfg(unix)]
pub(super) fn landed_lane_fixture(
    cleanup: Option<&str>,
) -> (
    tempfile::TempDir,
    crate::test_storage::TestStorage,
    crate::Broker,
) {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Auto cleanup test"]);
    git(
        &root,
        &["config", "user.email", "auto-cleanup@example.invalid"],
    );
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n").unwrap();
    std::fs::write(root.join("base.txt"), "base\n").unwrap();
    git(&root, &["add", ".gitignore", "base.txt"]);
    git(&root, &["commit", "-qm", "fixture"]);
    aethyme_testkit::ensure_origin(&root);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nsession_abandoned_after_hours = 72\nclosed_worktree_grace_hours = 0\n",
    )
    .unwrap();
    if let Some(cleanup) = cleanup {
        std::fs::write(root.join(".aethyme/config.toml"), cleanup).unwrap();
    }
    let storage = crate::test_storage::TestStorage::new();
    let broker = storage.open(&root).unwrap();
    (owner, storage, broker)
}

/// Start a session and commit one file in it; land it by pull request
/// with `style`, or leave it unlanded.
#[cfg(unix)]
pub(super) fn landed_lane_session(
    broker: &mut crate::Broker,
    label: &str,
    style: Option<aethyme_testkit::MergeStyle>,
) -> (crate::Session, PathBuf) {
    let session = broker.start_worktree(label, None).unwrap();
    let worktree = PathBuf::from(&session.worktree_path);
    let file = format!("work-{}.txt", session.id);
    std::fs::write(worktree.join(&file), format!("{label}\n")).unwrap();
    git(&worktree, &["add", &file]);
    git(&worktree, &["commit", "-qm", label]);
    if let Some(style) = style {
        let root = broker.main_root().to_path_buf();
        aethyme_testkit::land_as_pull_request(&root, &session.branch, style);
        if style == aethyme_testkit::MergeStyle::Squash {
            aethyme_testkit::delete_remote_branch(&root, &session.branch);
        }
    }
    (session, worktree)
}

/// Bind a holder process that no longer exists and push the session's
/// recorded and Git-visible activity `hours` into the past.
#[cfg(unix)]
pub(super) fn quiet_with_gone_holder(
    broker: &mut crate::Broker,
    session: &crate::Session,
    hours: u64,
) {
    let holder = crate::session_holder::AgentProcess {
        pid: i64::MAX,
        started: "Mon Jan 1 00:00:00 2024".into(),
        command: "fixture-agent".into(),
    };
    broker
        .store()
        .append_event(
            crate::events::SESSION_HOLDER_BOUND,
            Some(session.id),
            Some(&crate::events::session_holder_bound_payload(
                &holder, "fixture", None,
            )),
        )
        .unwrap();
    age_session_activity(broker, session, hours);
}

/// Push a session's recorded and Git-visible activity `hours` into the
/// past without binding another holder event.
#[cfg(unix)]
pub(super) fn age_session_activity(
    broker: &mut crate::Broker,
    session: &crate::Session,
    hours: u64,
) {
    let old_time = std::time::SystemTime::now() - Duration::from_secs(hours * 60 * 60);
    let old_ms = old_time
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let checkout = PathBuf::from(&session.worktree_path);
    let git_dir = crate::git::checked_worktree_git_dir(&checkout)
        .unwrap()
        .unwrap();
    for name in ["index", "HEAD"] {
        std::fs::OpenOptions::new()
            .write(true)
            .open(git_dir.join(name))
            .unwrap()
            .set_modified(old_time)
            .unwrap();
    }
    crate::worktree_status_activity::age_tree_for_test(&checkout, old_time);
    broker
        .store()
        .connection()
        .execute(
            "UPDATE sessions SET created_at = ?1, updated_at = ?1, last_activity_at = ?1 WHERE id = ?2",
            rusqlite::params![old_ms, session.id],
        )
        .unwrap();
}

#[cfg(unix)]
pub(super) fn record_merged_pull_request(
    broker: &mut crate::Broker,
    session_id: i64,
    pr_number: i64,
) {
    broker
        .store()
        .connection()
        .execute(
            "INSERT INTO pull_request_session_links (repository, pr_number, session_id, linked_at, link_source) VALUES ('fixture', ?1, ?2, 1, 'watch')",
            rusqlite::params![pr_number, session_id],
        )
        .unwrap();
    broker
        .store()
        .connection()
        .execute(
            "INSERT INTO pull_request_milestones (repository, pr_number, merged_at, first_seen_at, updated_at) VALUES ('fixture', ?1, 1, 1, 1)",
            [pr_number],
        )
        .unwrap();
}

/// A closed session whose checkout holds no commit of its own: contained
/// in the fetched default branch by ancestry and past its (zero) grace.
#[cfg(unix)]
pub(super) fn closed_landed_checkout(
    broker: &mut crate::Broker,
    label: &str,
) -> (crate::Session, PathBuf) {
    // Containment is proved against the fetched `origin/HEAD`.
    let root = broker.main_root().to_path_buf();
    git(&root, &["remote", "set-head", "origin", "main"]);
    let session = broker.start_worktree(label, None).unwrap();
    let worktree = PathBuf::from(&session.worktree_path);
    broker
        .close_abandoning_unpushed(session.id, "closed landed checkout fixture")
        .unwrap();
    (session, worktree)
}

/// The HEAD of a checkout, for a removal-attempt record.
#[cfg(unix)]
pub(super) fn checkout_head_of(worktree: &Path) -> String {
    GitRepo::discover(worktree).unwrap().head_commit().unwrap()
}

/// Limits of a test slice: the worker's, with a smaller allowance.
#[cfg(unix)]
pub(super) fn slice_allowing(removals: usize) -> crate::gc::CapacitySliceLimits {
    crate::gc::CapacitySliceLimits {
        removals,
        ..crate::gc::CapacitySliceLimits::WORKER
    }
}

#[cfg(unix)]
pub(super) fn limit_checkouts_to_one(broker: &crate::Broker) {
    std::fs::write(
        broker.main_root().join(".aethyme/config.toml"),
        "[worktrees]\nmax_checkouts = 1\n",
    )
    .unwrap();
}

/// A closed checkout the removal proofs keep: its notes are uncommitted.
#[cfg(unix)]
pub(super) fn closed_checkout_with_notes(
    broker: &mut crate::Broker,
    label: &str,
) -> (crate::Session, PathBuf) {
    let (session, worktree) = closed_landed_checkout(broker, label);
    std::fs::write(worktree.join("notes.txt"), "somebody's notes\n").unwrap();
    (session, worktree)
}

pub(super) const CACHEDIR_TAG: &str =
    "Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag.\n";

/// Lets a test remember a keep for files it wrote a moment ago, and
/// restores the settle time when it ends.
#[cfg(unix)]
pub(super) struct RememberFreshFiles;

#[cfg(unix)]
impl RememberFreshFiles {
    pub(super) fn new() -> Self {
        fast_judging::MEMO_SETTLE_OVERRIDE_MS.with(|cell| cell.set(Some(-60_000)));
        Self
    }
}

#[cfg(unix)]
impl Drop for RememberFreshFiles {
    fn drop(&mut self) {
        fast_judging::MEMO_SETTLE_OVERRIDE_MS.with(|cell| cell.set(None));
    }
}

#[cfg(unix)]
pub(super) fn kept_for(report: &AutoCleanupReport, worktree: &str) -> AutoKeptCheckout {
    report
        .kept
        .iter()
        .find(|kept| kept.worktree == worktree)
        .cloned()
        .unwrap_or_else(|| panic!("{worktree} is not kept: {report:#?}"))
}
