//! Closed checkouts and retirement runs more than one topic starts from.

use super::*;

pub(super) fn git(root: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    let git_keys = std::env::vars_os()
        .map(|(key, _)| key)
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
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub(super) fn git_status(root: &Path, args: &[&str]) -> bool {
    let mut command = Command::new("git");
    let git_keys = std::env::vars_os()
        .map(|(key, _)| key)
        .filter(|key| key.to_string_lossy().starts_with("GIT_"))
        .collect::<Vec<_>>();
    for key in git_keys {
        command.env_remove(key);
    }
    command
        .args(args)
        .current_dir(root)
        .output()
        .unwrap()
        .status
        .success()
}

pub(super) fn set_hook(hook: Option<Box<dyn FnMut()>>) {
    BEFORE_RETIRE_CLAIM.with(|cell| *cell.borrow_mut() = hook);
}

/// A repository with a local `origin` whose default branch is known, no
/// closed-checkout grace, an ignore rule for a file nothing regenerates,
/// and no process using any checkout.
pub(super) fn fixture() -> (
    tempfile::TempDir,
    crate::test_storage::TestStorage,
    crate::Broker,
) {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().join("repository");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Retire test"]);
    git(&root, &["config", "user.email", "retire@example.invalid"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\nsecrets.local\n").unwrap();
    std::fs::write(root.join("base.txt"), "base\n").unwrap();
    git(&root, &["add", ".gitignore", "base.txt"]);
    git(&root, &["commit", "-qm", "fixture"]);
    aethyme_testkit::ensure_origin(&root);
    git(&root, &["remote", "set-head", "origin", "main"]);
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nsession_abandoned_after_hours = 72\nclosed_worktree_grace_hours = 0\n",
    )
    .unwrap();
    let storage = crate::test_storage::TestStorage::new();
    let broker = storage.open(&root).unwrap();
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
    ));
    (owner, storage, broker)
}

/// Start a session, let `setup` work in its checkout, then close it.
pub(super) fn closed(
    broker: &mut crate::Broker,
    label: &str,
    setup: impl FnOnce(&Path),
) -> (crate::Session, PathBuf) {
    let session = broker.start_worktree(label, None).unwrap();
    let worktree = PathBuf::from(&session.worktree_path);
    setup(&worktree);
    broker
        .close_abandoning_unpushed(session.id, "retire fixture")
        .unwrap();
    (session, worktree)
}

pub(super) fn run(broker: &mut crate::Broker) -> CheckoutRetirementReport {
    broker
        .run_checkout_retirement(Instant::now() + Duration::from_secs(600))
        .unwrap()
}

/// The checkout is no longer there: gone, or (retired through an
/// archive) replaced by its tombstone.
pub(super) fn retired_away(worktree: &Path) -> bool {
    !worktree.exists() || crate::broker::tombstone::is_checkout_tombstone(worktree)
}

/// What [`archive_run`] did.
#[derive(Debug, Default)]
pub(super) struct ArchiveRunReport {
    pub(super) examined: usize,
    pub(super) retired_clean: usize,
    pub(super) retired_archived: usize,
}

/// Leave the tombstone a checkout retired through `archive` had before
/// snapshots, and record the archive with the session, as the lane did.
pub(super) fn leave_archive_tombstone(broker: &crate::Broker, session_id: i64, archive: &Path) {
    let session = broker.store_ref().session(session_id).unwrap();
    let worktree = Path::new(&session.worktree_path);
    let store = broker.store_ref();
    let mut recorded: std::collections::BTreeMap<i64, String> = store
        .meta_get(ARCHIVED_SESSIONS_KEY)
        .unwrap()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    recorded.insert(session_id, archive.to_string_lossy().into_owned());
    store
        .meta_set(
            ARCHIVED_SESSIONS_KEY,
            &serde_json::to_string(&recorded).unwrap(),
        )
        .unwrap();
    let note = format!(
        "{}\n\nSession {session_id} had no activity and its checkout was retired.\n\n\
             Bring it back with `{}`\n\nsession: {session_id}\narchive: {}\n",
        crate::broker::tombstone::TOMBSTONE_HEADER,
        crate::broker::restore_command(worktree),
        archive.display()
    );
    crate::broker::tombstone::write_tombstone_note(worktree, &note).unwrap();
}

/// Retire every closed checkout that needs one through the recovery
/// archive writer, as the lane did before snapshots, so the tests of
/// archive restore, tombstones and the archive bound still have archives
/// to work on. The clean ones go through the lane as usual.
pub(super) fn archive_run(broker: &mut crate::Broker) -> ArchiveRunReport {
    let mut report = ArchiveRunReport::default();
    let deadline = Instant::now() + Duration::from_secs(600);
    let sessions = broker
        .store_ref()
        .closed_spawned_sessions_after(0, 1000)
        .unwrap();
    for session in sessions {
        let worktree = PathBuf::from(&session.worktree_path);
        if !worktree.is_dir() || crate::broker::tombstone::is_checkout_tombstone(&worktree) {
            continue;
        }
        let mut run = broker
            .begin_checkout_retirement_run(deadline)
            .unwrap()
            .unwrap();
        let _lane = RetirementLaneScope::enter();
        let observation = run.process_use().unwrap();
        let _use = RunProcessUseScope::enter(observation);
        let context = broker
            .cleanup_resolve_retirement_context_until(Some(deadline))
            .unwrap();
        let plan = broker
            .cleanup_resolve_retirement_plan_with_context(session.id, false, &context)
            .unwrap();
        let preserves = !plan.unlanded_commits.is_empty()
            || plan.staged_patch_bytes > 0
            || plan.unstaged_patch_bytes > 0
            || !plan.untracked_files.is_empty()
            || !plan.ignored_files.is_empty();
        if !preserves {
            continue;
        }
        report.examined += 1;
        let outcome = broker
            .cleanup_resolve_retirement_apply(session.id, &plan.digest, false)
            .unwrap();
        if outcome.worktree_removed {
            leave_archive_tombstone(broker, session.id, &outcome.archive);
            broker.forget_keep(session.id);
            report.retired_archived += 1;
        }
    }
    if report.retired_archived > 0 {
        // What the lane's run does after it archived something.
        broker.record_recovery_archive_bound(deadline);
    }
    let rest = run(broker);
    report.retired_clean += rest.retired_clean;
    report
}

pub(super) fn is_cleaned(broker: &crate::Broker, session_id: i64) -> bool {
    broker
        .store_ref()
        .session(session_id)
        .unwrap()
        .cleanup_state
        == crate::SessionCleanupState::Cleaned
}

/// The archives written for `session_id`.
pub(super) fn archives(broker: &crate::Broker, session_id: i64) -> Vec<PathBuf> {
    broker
        .recovery_archive_roots()
        .iter()
        .filter_map(|root| std::fs::read_dir(root).ok())
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.starts_with(&format!("{session_id}-")) && !name.ends_with(".partial")
                    })
        })
        .collect()
}

pub(super) fn critical_memory() -> crate::checkout_trash::HostPressure {
    crate::checkout_trash::HostPressure {
        memory_critical: true,
        ..crate::checkout_trash::HostPressure::default()
    }
}

/// Record a pending trash entry for a new closed session, named as moved
/// in at `created_ms`, with the mover start time `creator_started_ms`
/// (0: unreadable); returns the session, the entry name and the trash.
pub(super) fn pending_trash_entry(
    broker: &mut crate::Broker,
    label: &str,
    created_ms: i64,
    creator_started_ms: i64,
) -> (crate::Session, String, PathBuf) {
    let (session, worktree) = closed(broker, label, |_| {});
    let pool = worktree.parent().unwrap().to_path_buf();
    let common = broker.main_git_common_dir().unwrap();
    let repo = crate::git::GitRepo::discover(broker.main_root()).unwrap();
    let mut pending = None;
    let trashed = crate::checkout_trash::move_worktree_to_trash(
        &repo,
        &common,
        &pool,
        &worktree,
        session.id,
        &mut |_, _, row| {
            pending = Some(row);
            Ok(())
        },
    )
    .unwrap();
    let mut row = pending.unwrap();
    row.creator_pid = 999_999;
    row.creator_started_ms = creator_started_ms;
    let name = format!("{created_ms:013}-{}-1-1", session.id);
    std::fs::rename(trashed.path(), trashed.trash_dir.join(&name)).unwrap();
    broker
        .record_checkout_trash_row(&trashed.trash_dir, &name, row)
        .unwrap();
    (session, name, trashed.trash_dir.clone())
}

/// A stale, unconfirmable entry: a day-old name, mover start time unread.
pub(super) fn stale_unconfirmable_trash_entry(
    broker: &mut crate::Broker,
    label: &str,
) -> (crate::Session, String, PathBuf) {
    pending_trash_entry(broker, label, 1, 0)
}

pub(super) fn row_of(
    broker: &crate::Broker,
    name: &str,
) -> Option<crate::checkout_trash::TrashRow> {
    broker
        .checkout_trash_rows()
        .values()
        .find_map(|entries| entries.get(name).copied())
}

/// Ignore `node_modules/` for every checkout of the fixture without a
/// tracked change (the common directory's `info/exclude`).
pub(super) fn exclude_node_modules(broker: &crate::Broker) {
    let info = broker.main_root().join(".git/info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("exclude"), "node_modules/\n").unwrap();
}

/// A closed checkout holding an ignored top-level and a nested
/// `node_modules`, an unignored `vendor` directory and an untracked note.
pub(super) fn closed_with_dependencies(
    broker: &mut crate::Broker,
    label: &str,
) -> (crate::Session, PathBuf) {
    exclude_node_modules(broker);
    // Populated after the close: closing already reclaims build output
    // and strips; these tests exercise the lane's pass.
    let (session, worktree) = closed(broker, label, |_| {});
    for dir in ["node_modules/left-pad", "packages/app/node_modules/dep"] {
        std::fs::create_dir_all(worktree.join(dir)).unwrap();
        std::fs::write(worktree.join(dir).join("index.js"), "module.exports = 1;\n").unwrap();
    }
    for dir in ["node_modules", "packages/app/node_modules"] {
        std::fs::write(worktree.join(dir).join(".package-lock.json"), "{}\n").unwrap();
    }
    std::fs::create_dir_all(worktree.join("vendor")).unwrap();
    std::fs::write(worktree.join("vendor/keep.js"), "kept\n").unwrap();
    (session, worktree)
}

pub(super) fn strip_pass(broker: &crate::Broker) -> crate::broker::strip::CheckoutStripReport {
    let far = Instant::now() + Duration::from_secs(600);
    let mut run = broker
        .begin_checkout_retirement_run(far)
        .unwrap()
        .expect("open paths resolve");
    broker.strip_closed_checkouts(&mut run, far, crate::broker::strip::STRIP_CHECKOUTS_PER_RUN)
}

/// A checkout holding an unpushed commit and an untracked file, retired
/// through an archive; returns the session, its path and archived HEAD.
pub(super) fn retired_with_archive(
    broker: &mut crate::Broker,
    label: &str,
) -> (crate::Session, PathBuf, String) {
    let (session, worktree) = closed(broker, label, |worktree| {
        std::fs::write(worktree.join("work.txt"), "committed, not pushed\n").unwrap();
        git(worktree, &["add", "work.txt"]);
        git(
            worktree,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "commit",
                "-qm",
                "unpushed work",
            ],
        );
        std::fs::write(worktree.join("notes.txt"), "untracked notes\n").unwrap();
    });
    let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_string();
    let report = archive_run(broker);
    assert_eq!(report.retired_archived, 1, "{report:#?}");
    (session, worktree, head)
}

pub(super) fn note_at(worktree: &Path) -> String {
    crate::broker::tombstone::read_checkout_tombstone(worktree)
        .unwrap()
        .expect("the tombstone is there")
}

/// A tombstone that names no archive, as an older broker could leave when
/// it did not find the one it had just written.
pub(super) fn write_branch_tombstone(worktree: &Path, session_id: i64) -> String {
    let note = format!(
        "{}\n\nAll of its work is saved: it was all committed.\n\nsession: {session_id}\n",
        crate::broker::tombstone::TOMBSTONE_HEADER
    );
    crate::broker::tombstone::write_tombstone_note(worktree, &note).unwrap();
    note
}
