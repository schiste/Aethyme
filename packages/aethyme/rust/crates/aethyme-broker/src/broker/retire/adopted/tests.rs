//! Closed adopted checkouts against real Git worktrees.

use super::*;
use std::process::Command;
use std::time::{Duration, SystemTime};

/// Git from `PATH`, without the caller's own `GIT_*` settings.
fn git(root: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let output = command.args(args).current_dir(root).output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

struct Fixture {
    owner: tempfile::TempDir,
    _storage: crate::test_storage::TestStorage,
    broker: Broker,
    /// The broker's own worktree pool.
    pool: PathBuf,
}

/// A repository whose pool exists (one session was started in it).
fn fixture(cleanup: &str) -> Fixture {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().join("repository");
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Adopted test"]);
    git(&root, &["config", "user.email", "adopted@example.invalid"]);
    std::fs::write(root.join(".gitignore"), "/.aethyme/\nignored/\n").unwrap();
    std::fs::write(root.join("base.txt"), "base\n").unwrap();
    git(&root, &["add", ".gitignore", "base.txt"]);
    git(&root, &["commit", "-qm", "fixture"]);
    aethyme_testkit::ensure_origin(&root);
    git(&root, &["remote", "set-head", "origin", "main"]);
    std::fs::write(
        root.join(".aethyme/broker.toml"),
        "[retention]\nsession_abandoned_after_hours = 72\nclosed_worktree_grace_hours = 0\n",
    )
    .unwrap();
    if !cleanup.is_empty() {
        std::fs::write(
            root.join(".aethyme/config.toml"),
            format!("[cleanup]\n{cleanup}\n"),
        )
        .unwrap();
    }
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
    ));
    let spawned = broker.start_worktree("makes the pool", None).unwrap();
    let pool = Path::new(&spawned.worktree_path)
        .parent()
        .unwrap()
        .to_path_buf();
    Fixture {
        owner,
        _storage: storage,
        broker,
        pool,
    }
}

impl Fixture {
    /// A worktree somebody made at `path`, adopted, worked in and closed.
    fn adopted(&mut self, path: &Path, work: impl FnOnce(&Path)) -> crate::Session {
        let root = self.broker.main_root().to_path_buf();
        let branch = path.file_name().unwrap().to_str().unwrap().to_string();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        git(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                &branch,
                path.to_str().unwrap(),
            ],
        );
        self.adopt_and_close(path, work)
    }

    fn adopt_and_close(&mut self, path: &Path, work: impl FnOnce(&Path)) -> crate::Session {
        let session = self.broker.adopt(path, Some("adopted work")).unwrap();
        assert_eq!(session.origin, crate::SessionOrigin::Adopted);
        work(path);
        self.broker
            .close_abandoning_unpushed(session.id, "adopted fixture")
            .unwrap();
        self.broker.store_ref().session(session.id).unwrap()
    }

    /// Closed and last touched `days` ago.
    fn age(&self, session: &crate::Session, days: u64) {
        let ago = Duration::from_secs(days * 24 * 3_600);
        self.closed_ago(session.id, days);
        let then = SystemTime::now() - ago;
        let worktree = Path::new(&session.worktree_path);
        let admin = PathBuf::from(git(worktree, &["rev-parse", "--absolute-git-dir"]));
        crate::worktree_status_activity::age_tree_for_test(worktree, then);
        for name in ["index", "HEAD", "logs/HEAD"] {
            if let Ok(file) = std::fs::File::open(admin.join(name)) {
                file.set_modified(then).unwrap();
            }
        }
    }

    fn closed_ago(&self, session_id: i64, days: u64) {
        let at = crate::clock::epoch_ms() - i64::try_from(days).unwrap() * DAY_MS;
        self.broker
            .store_ref()
            .connection()
            .execute(
                "UPDATE sessions SET closed_at = ?1 WHERE id = ?2",
                rusqlite::params![at, session_id],
            )
            .unwrap();
    }

    fn run(&mut self) -> CheckoutRetirementReport {
        self.broker
            .run_checkout_retirement(Instant::now() + Duration::from_secs(600))
            .unwrap()
    }

    /// The lane keeps the checkout under `code`, and it is untouched.
    fn assert_kept(&mut self, session: &crate::Session, code: &str) {
        let report = self.run();
        assert_eq!(
            report.adopted.kept_by_reason.get(code),
            Some(&1),
            "{code}: {report:#?}"
        );
        assert_eq!(report.adopted.retired, 0, "{report:#?}");
        assert!(Path::new(&session.worktree_path).join("base.txt").is_file());
        assert_eq!(
            self.broker
                .store_ref()
                .session(session.id)
                .unwrap()
                .cleanup_state,
            crate::SessionCleanupState::Closed
        );
    }
}

/// The whole point: nobody asked, the checkout goes, and everything Git did
/// not hold comes back from its snapshot.
#[test]
fn an_unused_adopted_checkout_is_snapshotted_then_retired_and_can_come_back() {
    let mut fixture = fixture("");
    let path = fixture.pool.join("hand-made");
    let session = fixture.adopted(&path, |worktree| {
        std::fs::write(worktree.join("landed.txt"), "never landed\n").unwrap();
        git(worktree, &["add", "landed.txt"]);
        git(worktree, &["commit", "-qm", "unlanded"]);
        std::fs::write(worktree.join("staged.txt"), "staged\n").unwrap();
        git(worktree, &["add", "staged.txt"]);
        std::fs::write(worktree.join("base.txt"), "edited\n").unwrap();
        std::fs::write(worktree.join("untracked.txt"), "untracked\n").unwrap();
    });
    let head = git(&path, &["rev-parse", "HEAD"]);
    fixture.age(&session, 4);

    let report = fixture.run();

    assert_eq!(report.adopted.retired, 1, "{report:#?}");
    assert!(!path.exists());
    let root = fixture.broker.main_root().to_path_buf();
    assert!(!git(&root, &["worktree", "list", "--porcelain"]).contains("hand-made"));
    let snapshot = super::super::super::snapshot::snapshot_ref(session.id);
    git(&root, &["merge-base", "--is-ancestor", &head, &snapshot]);
    let row = fixture.broker.store_ref().session(session.id).unwrap();
    assert_eq!(row.cleanup_state, crate::SessionCleanupState::Cleaned);

    let recorded = PathBuf::from(&session.worktree_path);
    assert!(fixture.broker.recreate_retired_checkout(&recorded).unwrap());

    assert_eq!(git(&path, &["rev-parse", "HEAD"]), head);
    let read = |name: &str| std::fs::read_to_string(path.join(name)).unwrap();
    assert_eq!(read("base.txt"), "edited\n");
    assert_eq!(read("untracked.txt"), "untracked\n");
    assert_eq!(
        git(&path, &["diff", "--cached", "--name-only"]),
        "staged.txt"
    );
}

/// The commits landed, but a file Git never held is still saved first; and a
/// detached checkout comes back detached.
#[test]
fn a_landed_detached_checkout_still_saves_its_untracked_file() {
    let mut fixture = fixture("");
    let root = fixture.broker.main_root().to_path_buf();
    let path = fixture.pool.join("detached");
    git(
        &root,
        &["worktree", "add", "-q", "--detach", path.to_str().unwrap()],
    );
    let session = fixture.adopt_and_close(&path, |worktree| {
        std::fs::write(worktree.join("notes.txt"), "only here\n").unwrap();
    });
    fixture.age(&session, 4);

    let report = fixture.run();

    assert_eq!(report.adopted.retired, 1, "{report:#?}");
    assert!(!path.exists());
    let recorded = PathBuf::from(&session.worktree_path);
    assert!(fixture.broker.recreate_retired_checkout(&recorded).unwrap());
    assert_eq!(
        std::fs::read_to_string(path.join("notes.txt")).unwrap(),
        "only here\n"
    );
    assert_eq!(git(&path, &["rev-parse", "--abbrev-ref", "HEAD"]), "HEAD");
}

#[test]
fn the_setting_moves_the_age_and_zero_turns_it_off() {
    for (cleanup, days, retired, waiting) in [
        ("", 2, 0, 1),
        ("retire_adopted_checkouts_after_days = 1", 2, 1, 0),
        ("retire_adopted_checkouts_after_days = 30", 20, 0, 1),
        ("retire_adopted_checkouts_after_days = 0", 90, 0, 0),
        ("auto_remove = false", 90, 0, 0),
    ] {
        let mut fixture = fixture(cleanup);
        let path = fixture.pool.join("by-setting");
        let session = fixture.adopted(&path, |_| {});
        fixture.age(&session, days);

        let report = fixture.run();

        assert_eq!(report.adopted.retired, retired, "{cleanup}: {report:#?}");
        assert_eq!(report.adopted.waiting, waiting, "{cleanup}: {report:#?}");
        assert_eq!(path.exists(), retired == 0, "{cleanup}");
    }
}

/// Closed long ago is not unused: somebody still works there.
#[test]
fn recent_work_in_a_long_closed_checkout_keeps_it() {
    let mut fixture = fixture("");
    let path = fixture.pool.join("still-worked-in");
    let session = fixture.adopted(&path, |_| {});
    fixture.age(&session, 10);
    std::fs::write(path.join("today.txt"), "new\n").unwrap();
    fixture.assert_kept(&session, "adopted_recent");
}

#[test]
fn checkouts_outside_the_brokers_pool_are_kept_by_name() {
    let mut fixture = fixture("");
    let elsewhere = fixture.owner.path().join("elsewhere/mine");
    let codex = fixture.owner.path().join(".codex/worktrees/theirs");
    let mine = fixture.adopted(&elsewhere, |_| {});
    fixture.age(&mine, 90);
    fixture.assert_kept(&mine, "adopted_outside_pool");
    let theirs = fixture.adopted(&codex, |_| {});
    fixture.age(&theirs, 90);
    fixture.assert_kept(&theirs, "adopted_foreign_tool");
}

#[test]
fn the_primary_checkout_is_never_retired() {
    let mut fixture = fixture("");
    let root = fixture.broker.main_root().to_path_buf();
    let session = fixture.adopt_and_close(&root, |_| {});
    fixture.closed_ago(session.id, 90);
    fixture.assert_kept(&session, "adopted_outside_pool");
}

#[test]
fn a_checkout_git_no_longer_lists_is_kept() {
    let mut fixture = fixture("");
    let path = fixture.pool.join("orphan");
    let session = fixture.adopted(&path, |_| {});
    fixture.age(&session, 90);
    let admin = git(&path, &["rev-parse", "--absolute-git-dir"]);
    std::fs::remove_dir_all(admin).unwrap();
    fixture.assert_kept(&session, "adopted_unregistered");
}

#[test]
fn a_worktree_inside_it_or_a_pin_keeps_it() {
    let mut nested = fixture("");
    let path = nested.pool.join("outer");
    let session = nested.adopted(&path, |worktree| {
        git(
            worktree,
            &["worktree", "add", "-q", "--detach", "ignored/inner"],
        );
    });
    nested.age(&session, 90);
    nested.assert_kept(&session, "adopted_nested_worktree");

    let mut pinned = fixture("keep = [\"pinned-*\"]");
    let path = pinned.pool.join("pinned-one");
    let session = pinned.adopted(&path, |_| {});
    pinned.age(&session, 90);
    pinned.assert_kept(&session, "adopted_pinned");
}

/// Git never mentions a clone in an ignored folder and the snapshot does not
/// save it, so its unpushed commit would go with the checkout.
#[test]
fn a_repository_in_an_ignored_folder_keeps_it() {
    for bare in [false, true] {
        let mut fixture = fixture("");
        let path = fixture.pool.join("holds-a-clone");
        let session = fixture.adopted(&path, |worktree| {
            let clone = worktree.join("ignored/deep/tool");
            std::fs::create_dir_all(&clone).unwrap();
            if bare {
                git(&clone, &["init", "-q", "--bare"]);
            } else {
                git(&clone, &["init", "-q"]);
            }
        });
        fixture.age(&session, 90);
        fixture.assert_kept(&session, "adopted_nested_repository");
        assert!(path.join("ignored/deep/tool").is_dir());
    }
}

/// Ordinary ignored content, and a repository inside a folder a package
/// manager rebuilds, do not keep a checkout.
#[test]
fn regenerable_ignored_folders_do_not_keep_it() {
    let mut fixture = fixture("");
    let path = fixture.pool.join("holds-caches");
    let session = fixture.adopted(&path, |worktree| {
        let modules = worktree.join("ignored/node_modules");
        std::fs::create_dir_all(modules.join("dependency/.git")).unwrap();
        std::fs::write(modules.join(".package-lock.json"), "{}").unwrap();
        std::fs::write(worktree.join("ignored/build.log"), "log\n").unwrap();
    });
    fixture.age(&session, 90);
    let report = fixture.run();
    assert_eq!(report.adopted.retired, 1, "{report:#?}");
    assert!(!path.exists());
}

#[test]
fn a_scan_that_cannot_finish_never_rules_a_repository_out() {
    let folder = tempfile::tempdir().unwrap();
    git(folder.path(), &["init", "-q"]);
    let now = Instant::now();
    assert!(super::super::adopted_nested::may_hold_repository(
        folder.path(),
        now
    ));
    let later = now + Duration::from_secs(60);
    assert!(!super::super::adopted_nested::may_hold_repository(
        folder.path(),
        later
    ));
}

/// A newer session at the path owns the folder, open or closed.
#[test]
fn a_newer_session_at_the_path_keeps_it() {
    let mut fixture = fixture("");
    let path = fixture.pool.join("reused");
    let old = fixture.adopted(&path, |_| {});
    fixture.age(&old, 90);
    let newer = fixture.broker.adopt(&path, Some("newer work")).unwrap();
    assert_ne!(newer.id, old.id);

    let report = fixture.run();
    assert_eq!(report.adopted.retired, 0, "{report:#?}");
    assert!(path.join("base.txt").is_file());

    // The newer one is closed since yesterday: the old row does not decide.
    fixture
        .broker
        .close_abandoning_unpushed(newer.id, "adopted fixture")
        .unwrap();
    fixture.age(&newer, 1);
    let report = fixture.run();
    assert_eq!(report.adopted.retired, 0, "{report:#?}");
    assert!(path.join("base.txt").is_file());
}

/// What a spawned checkout's three-day deadline overrides still keeps an
/// adopted one after ninety days.
#[test]
fn leases_gates_and_operations_keep_it_at_any_age() {
    let mut fixture = fixture("");
    let leased_path = fixture.pool.join("leased");
    let leased = fixture.adopted(&leased_path, |_| {});
    fixture.age(&leased, 90);
    fixture
        .broker
        .store()
        .claim_lease(leased.id, "src/held.rs", None)
        .unwrap();
    fixture.assert_kept(&leased, "lease_held");

    let gated_path = fixture.pool.join("gated");
    let gated = fixture.adopted(&gated_path, |_| {});
    fixture.age(&gated, 90);
    // A gate record that cannot be read is a gate that may be running.
    let running = fixture.broker.main_root().join(".aethyme/run");
    let record = crate::gates::running_dir(fixture.broker.main_root());
    assert!(record.starts_with(&running));
    std::fs::create_dir_all(&record).unwrap();
    std::fs::write(record.join(format!("{}-test.pid", gated.id)), "garbled").unwrap();
    fixture.assert_kept(&gated, "gates_unknown");

    let operating_path = fixture.pool.join("operating");
    let operating = fixture.adopted(&operating_path, |_| {});
    fixture.age(&operating, 90);
    let operation = fixture
        .broker
        .store()
        .create_coordinated_operation(&crate::NewCoordinatedOperation {
            session_id: operating.id,
            provider: crate::OperationProvider::Git,
            repository: "fixture".into(),
            scope: "refs/heads/operating".into(),
            effect: crate::OperationEffect::Write,
            authorization_reason: Some("test".into()),
            command_json: "[]".into(),
            pid: i64::from(std::process::id()),
            host_operation_id: None,
            identity_provenance: crate::OperationIdentityProvenance::LocalRepository,
        })
        .unwrap();
    fixture
        .broker
        .store_ref()
        .connection()
        .execute(
            "UPDATE coordinated_operations SET status = 'outcome_unknown' WHERE id = ?1",
            [operation.id],
        )
        .unwrap();
    fixture.assert_kept(&operating, "operation_unresolved");
}

#[test]
fn a_lock_a_merge_or_a_process_keeps_it_at_any_age() {
    let mut fixture = fixture("");
    let root = fixture.broker.main_root().to_path_buf();
    let locked_path = fixture.pool.join("locked");
    let locked = fixture.adopted(&locked_path, |_| {});
    git(
        &root,
        &[
            "worktree",
            "lock",
            "--reason",
            "mine",
            &locked.worktree_path,
        ],
    );
    fixture.age(&locked, 90);
    fixture.assert_kept(&locked, "worktree_locked");

    let merging_path = fixture.pool.join("merging");
    let merging = fixture.adopted(&merging_path, |worktree| {
        git(worktree, &["commit", "-q", "--allow-empty", "-m", "ours"]);
        git(worktree, &["checkout", "-q", "-b", "side", "HEAD~1"]);
        std::fs::write(worktree.join("side.txt"), "side\n").unwrap();
        git(worktree, &["add", "side.txt"]);
        git(worktree, &["commit", "-qm", "side"]);
        git(worktree, &["checkout", "-q", "merging"]);
        git(worktree, &["merge", "-q", "--no-commit", "--no-ff", "side"]);
    });
    fixture.age(&merging, 90);
    fixture.assert_kept(&merging, "operation_in_progress");

    let used_path = fixture.pool.join("used");
    let used = fixture.adopted(&used_path, |_| {});
    fixture.age(&used, 90);
    crate::session_holder::set_process_use_snapshot_for_tests(Some(
        crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
            pid: std::process::id(),
            command: "editor".into(),
            descriptor: "cwd".into(),
            file_type: Some("DIR".into()),
            path: std::fs::canonicalize(&used_path).unwrap(),
        }]),
    ));
    fixture.assert_kept(&used, "process_using_checkout");
}

/// More untracked content than a snapshot takes: kept, never cut short.
#[test]
fn a_checkout_too_large_to_save_is_kept() {
    let mut fixture = fixture("");
    let path = fixture.pool.join("large");
    let session = fixture.adopted(&path, |worktree| {
        // Sparse: no bytes are written.
        std::fs::File::create(worktree.join("large.bin"))
            .unwrap()
            .set_len(2 * 1024 * 1024 * 1024 + 1)
            .unwrap();
    });
    fixture.age(&session, 90);
    fixture.assert_kept(&session, "snapshot_too_large");
}

/// The move is bound to the folder that was judged: outside the judgement,
/// or once the registration is another one, no adopted checkout is moved.
#[test]
fn only_the_judged_folder_may_be_moved() {
    let mut fixture = fixture("");
    let path = fixture.pool.join("judged");
    let session = fixture.adopted(&path, |_| {});
    let broker = &fixture.broker;
    assert!(broker.trash_pool_for(&session, &path).is_none());
    let common = broker.main_git_common_dir().unwrap();
    let identity = AdoptedIdentity::read(broker.repo_handle(), &common, &path).unwrap();
    {
        let _scope = super::super::adopted_scope::AdoptedMoveScope::enter(session.id, identity);
        assert!(broker.trash_pool_for(&session, &path).is_some());
        let mut other = session.clone();
        other.id += 1;
        assert!(broker.trash_pool_for(&other, &path).is_none());
        // Another folder took the place of the judged one.
        let aside = fixture.owner.path().join("aside");
        std::fs::rename(&path, &aside).unwrap();
        std::fs::create_dir(&path).unwrap();
        std::fs::copy(aside.join(".git"), path.join(".git")).unwrap();
        assert!(broker.trash_pool_for(&session, &path).is_none());
    }
    assert!(broker.trash_pool_for(&session, &path).is_none());
}

/// A reviewed resolve renames an adopted checkout into its pool's trash. Git's
/// removal deleted the whole tree while holding the repository's lock.
#[test]
fn a_reviewed_resolve_moves_an_adopted_checkout_to_the_trash() {
    let mut fixture = fixture("");
    let path = fixture.pool.join("resolved");
    let session = fixture.adopted(&path, |worktree| {
        std::fs::write(worktree.join("kept.txt"), "work\n").unwrap();
        git(worktree, &["add", "kept.txt"]);
        git(worktree, &["commit", "-qm", "work"]);
    });
    let plan = fixture
        .broker
        .cleanup_resolve_retirement_plan(session.id, true)
        .unwrap();
    fixture
        .broker
        .cleanup_resolve_retirement_apply(session.id, &plan.digest, true)
        .unwrap();
    assert!(!path.exists());
    let trash = fixture.pool.join(crate::checkout_trash::TRASH_DIR);
    let moved = std::fs::read_dir(&trash)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| crate::checkout_trash::is_broker_entry_name_for(name, session.id))
        .collect::<Vec<_>>();
    assert_eq!(moved.len(), 1, "{moved:?}");
    assert!(trash.join(&moved[0]).join("kept.txt").is_file());
}

/// A checkout refused only for a busy JJ workspace lock is judged again
/// within minutes, however often that happened.
#[test]
fn a_busy_workspace_lock_is_asked_again_within_minutes() {
    let mut fixture = fixture("");
    let path = fixture.pool.join("busy");
    let session = fixture.adopted(&path, |_| {});
    let broker = &fixture.broker;
    let code = super::super::super::retire_deadline::trash_refusal_code(
        "session 7: the JJ workspace lock stayed busy for 3 s",
    );
    assert_eq!(code, "workspace_lock_busy");
    for _ in 0..4 {
        broker.remember_keep(&session, code, None);
    }
    let now = crate::clock::epoch_ms();
    assert!(broker.remembered_keep_holds(&session, now + 60_000));
    assert!(!broker.remembered_keep_holds(&session, now + 6 * 60_000));
    // A refusal about the checkout itself still backs off.
    broker.remember_keep(&session, "trash_refused", None);
    assert!(broker.remembered_keep_holds(&session, now + 6 * 60_000));
}
