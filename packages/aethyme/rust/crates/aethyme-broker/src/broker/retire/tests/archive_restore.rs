//! Restoring a checkout from its archive.

use super::*;

/// End to end: a checkout holding an unpushed commit, a staged change,
/// an unstaged change, an untracked file and an ignored local file is
/// archived and removed, and reusing it brings back the same tree from
/// the archive; the archive stays.
#[test]
fn a_retired_archived_checkout_is_restored_for_reuse() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree) = closed(&mut broker, "restore me", |worktree| {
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
        std::fs::write(worktree.join("work.txt"), "staged change\n").unwrap();
        git(worktree, &["add", "work.txt"]);
        std::fs::write(worktree.join("base.txt"), "unstaged change\n").unwrap();
        std::fs::write(worktree.join("notes.txt"), "untracked notes\n").unwrap();
        std::fs::write(worktree.join("secrets.local"), "local only\n").unwrap();
    });
    let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_string();

    let report = archive_run(&mut broker);

    assert_eq!(report.retired_archived, 1, "{report:#?}");
    // The path does not vanish: a tombstone says what happened and how
    // to bring it back, and every lane recognises it.
    assert!(crate::broker::tombstone::is_checkout_tombstone(&worktree));
    let note =
        std::fs::read_to_string(worktree.join(crate::broker::tombstone::TOMBSTONE_FILE)).unwrap();
    assert!(note.contains("--reuse"), "{note}");
    assert!(note.contains("archive: "), "{note}");
    // Asked afresh (the earlier pass remembered the session as handled),
    // the strip pass keeps the tombstone as such.
    broker
        .update_meta_json(
            crate::broker::strip::CHECKOUT_STRIP_DONE_KEY,
            |stored: &mut std::collections::BTreeMap<i64, i64>| {
                stored.remove(&session.id);
            },
        )
        .unwrap();
    let strip = strip_pass(&broker);
    assert_eq!(strip.refused.get("tombstone"), Some(&1), "{strip:#?}");
    let again = archive_run(&mut broker);
    assert_eq!(again.examined, 0, "{again:#?}");
    assert!(crate::broker::tombstone::is_checkout_tombstone(&worktree));
    // A command naming the archived session answers with the restore
    // action and its command.
    let refusal = crate::session_auto_close::closed_session_refusal(broker.store_ref(), session.id);
    assert!(refusal.contains("restore_required"), "{refusal}");
    // ... and as data for `--json` callers.
    let action = crate::session_auto_close::take_refusal_action()
        .expect("the refusal leaves its structured action");
    assert_eq!(action["code"], "restore_required");
    assert_eq!(action["session_id"], session.id);
    assert_eq!(
        action["command"],
        crate::broker::restore_command(&worktree).as_str()
    );
    assert!(refusal.contains("--reuse"), "{refusal}");
    // A new session with the same task never gets the tombstone's path.
    let fresh = broker.start_worktree("restore me", None).unwrap();
    assert_ne!(PathBuf::from(&fresh.worktree_path), worktree);
    // The session record says it has something to restore.
    assert_eq!(broker.session_archive_recorded(session.id), Some(true));
    // Its local branch was deleted meanwhile: the restore recreates it
    // from the tip the archive recorded.
    if git_status(
        broker.main_root(),
        &["rev-parse", "--verify", "--quiet", &session.branch],
    ) {
        git(broker.main_root(), &["branch", "-D", &session.branch]);
    }
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());

    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]).trim(), head);
    assert_eq!(
        git(&worktree, &["symbolic-ref", "--short", "HEAD"]).trim(),
        session.branch
    );
    assert_eq!(
        git(&worktree, &["show", ":work.txt"]),
        "staged change\n",
        "the staged change is staged again"
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join("base.txt")).unwrap(),
        "unstaged change\n"
    );
    assert_eq!(
        git(&worktree, &["diff", "--cached", "--name-only"]).trim(),
        "work.txt"
    );
    assert_eq!(git(&worktree, &["diff", "--name-only"]).trim(), "base.txt");
    assert_eq!(
        std::fs::read_to_string(worktree.join("notes.txt")).unwrap(),
        "untracked notes\n"
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join("secrets.local")).unwrap(),
        "local only\n"
    );
    assert!(
        !archives(&broker, session.id).is_empty(),
        "the archive stays"
    );
}

/// Reuse of the retired checkout refuses, counted, with its tombstone
/// exactly as it was.
fn assert_refused_as_unknown(broker: &crate::Broker, worktree: &Path) -> String {
    let note = note_at(worktree);
    let recorder = crate::phase_telemetry::Recorder::default();
    let error = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker
            .recreate_retired_checkout(worktree)
            .expect_err("an archive that cannot be looked at refuses")
            .to_string()
    };
    assert!(error.contains("cannot tell"), "{error}");
    assert!(error.contains("--reuse"), "{error}");
    assert_eq!(note_at(worktree), note);
    let (_, counts) = recorder.totals();
    assert_eq!(
        counts.get("checkout_restore_refused_archive_unknown"),
        Some(&1),
        "{counts:?}"
    );
    assert_eq!(
        counts.get("checkout_restore_archive_lookup"),
        Some(&1),
        "{counts:?}"
    );
    error
}

/// Retiring through an archive deletes the branch: put it back where it
/// was, for what a branch without the uncommitted work must not replace.
fn recreate_branch(broker: &crate::Broker, session: &crate::Session, head: &str) {
    git(broker.main_root(), &["branch", &session.branch, head]);
}

/// Forget which archive was recorded with the sessions.
fn forget_recorded_archives(broker: &crate::Broker) {
    broker
        .store_ref()
        .meta_set(ARCHIVED_SESSIONS_KEY, "{}")
        .unwrap();
}

/// The archive directory is out of reach: whether the tombstone, the
/// record or neither names the archive, nothing is recreated from the
/// branch and the tombstone stays. Mutations caught: removing the
/// tombstone before the lookup, reading a missing directory as no
/// archive, ignoring the name in the tombstone, ignoring the record,
/// offering the branch when it is gone, offering it without `--detach`.
#[test]
fn an_archive_out_of_reach_refuses_the_restore_and_keeps_the_tombstone() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree, head) = retired_with_archive(&mut broker, "out of reach");
    let recorded = broker
        .store_ref()
        .meta_get(ARCHIVED_SESSIONS_KEY)
        .unwrap()
        .unwrap();
    let note = note_at(&worktree);
    let archives = broker
        .pool_recovery_archive_root(false)
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let away = archives.with_file_name(".archives-away");
    std::fs::rename(&archives, &away).unwrap();
    // Named by the tombstone only.
    forget_recorded_archives(&broker);
    // The branch is gone: no command that needs it is offered.
    let error = assert_refused_as_unknown(&broker, &worktree);
    assert!(error.contains("proven gone"), "{error}");
    assert!(error.contains("available and readable"), "{error}");
    assert!(error.contains("may be in that archive too"), "{error}");
    assert!(!error.contains("git worktree add"), "{error}");
    // The branch is there, and must not stand in for the archive. The
    // offered command leaves it free for the later restore.
    recreate_branch(&broker, &session, &head);
    let error = assert_refused_as_unknown(&broker, &worktree);
    assert!(
        error.contains(&format!(
            "git worktree add --detach <new path> {}",
            session.branch
        )),
        "{error}"
    );
    let root = broker.main_root().to_path_buf();
    let meanwhile = root.with_file_name("meanwhile");
    git(
        &root,
        &[
            "worktree",
            "add",
            "--detach",
            &meanwhile.to_string_lossy(),
            &session.branch,
        ],
    );
    // Named by the record only.
    broker
        .store_ref()
        .meta_set(ARCHIVED_SESSIONS_KEY, &recorded)
        .unwrap();
    assert!(crate::broker::tombstone::remove_checkout_tombstone(
        &worktree
    ));
    write_branch_tombstone(&worktree, session.id);
    assert_refused_as_unknown(&broker, &worktree);
    // Reachable again: restored, uncommitted content included.
    std::fs::rename(&away, &archives).unwrap();
    assert!(note.contains("archive: "), "{note}");
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    assert!(worktree.join("notes.txt").is_file());
}

/// Named nowhere, with an archive directory whose marker cannot be read:
/// unknown, then found by the listing. Mutation caught: skipping a root
/// that cannot be resolved.
#[test]
fn an_unresolved_archive_directory_refuses_a_branch_tombstone() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree, _) = retired_with_archive(&mut broker, "unresolved root");
    forget_recorded_archives(&broker);
    assert!(crate::broker::tombstone::remove_checkout_tombstone(
        &worktree
    ));
    write_branch_tombstone(&worktree, session.id);
    let marker = broker
        .pool_recovery_archive_root(false)
        .unwrap()
        .with_file_name(".aethyme-recovery-archives-root.json");
    let readable = std::fs::read(&marker).unwrap();
    std::fs::write(&marker, "not json").unwrap();
    let error = assert_refused_as_unknown(&broker, &worktree);
    assert!(error.contains("available and readable"), "{error}");
    // An incomplete binding has its own way out.
    use crate::store::repository_binding::RepositoryWorktreeBindingState as State;
    for (state, recoverable) in [
        (Some(State::RecoveryRequired), true),
        (Some(State::FreshReserved), true),
        (Some(State::Bound), false),
        (None, false),
    ] {
        let next = archive_lookup::UnknownArchive::unresolved_roots(state).next;
        assert_eq!(
            next.contains("aethyme broker advanced worktree-root recovery plan"),
            recoverable,
            "{next}"
        );
    }
    std::fs::write(&marker, readable).unwrap();
    // The record cannot be read: unknown too. What the refusal prints
    // only reads the database.
    broker
        .store_ref()
        .meta_set(ARCHIVED_SESSIONS_KEY, "not json")
        .unwrap();
    let error = assert_refused_as_unknown(&broker, &worktree);
    assert!(error.contains("sqlite3 -readonly"), "{error}");
    assert!(error.contains("README.md"), "{error}");
    for write in ["UPDATE", "DELETE", "INSERT", "REPLACE"] {
        assert!(!error.to_uppercase().contains(write), "{error}");
    }
    forget_recorded_archives(&broker);
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    assert!(worktree.join("notes.txt").is_file());
}

/// An archive with content but no readable manifest is neither there nor
/// gone, named or only listed. Mutation caught: reading a manifest that
/// is not a file, or not there, as no archive.
#[test]
fn an_archive_without_a_readable_manifest_refuses_the_restore() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree, _) = retired_with_archive(&mut broker, "no manifest");
    let archive = broker.newest_recovery_archive(session.id).unwrap();
    let manifest = archive.join(crate::cleanup_resolve::MANIFEST_FILE);
    let aside = archive.join("manifest-aside");
    std::fs::rename(&manifest, &aside).unwrap();
    let error = assert_refused_as_unknown(&broker, &worktree);
    assert!(error.contains("copy out what you need"), "{error}");
    std::fs::create_dir(&manifest).unwrap();
    assert_refused_as_unknown(&broker, &worktree);
    forget_recorded_archives(&broker);
    assert!(crate::broker::tombstone::remove_checkout_tombstone(
        &worktree
    ));
    write_branch_tombstone(&worktree, session.id);
    assert_refused_as_unknown(&broker, &worktree);
    std::fs::remove_dir(&manifest).unwrap();
    std::fs::rename(&aside, &manifest).unwrap();
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    assert!(worktree.join("notes.txt").is_file());
}

/// The tombstone names another session's archive: never restored here,
/// and never read as none. Mutation caught: dropping the name check.
#[test]
fn a_tombstone_naming_another_sessions_archive_refuses_the_restore() {
    let (_owner, _storage, mut broker) = fixture();
    let (_session, worktree, _) = retired_with_archive(&mut broker, "mine");
    let (other, _, _) = retired_with_archive(&mut broker, "other");
    let archive = broker.newest_recovery_archive(other.id).unwrap();
    assert!(crate::broker::tombstone::remove_checkout_tombstone(
        &worktree
    ));
    crate::broker::tombstone::write_tombstone_note(
        &worktree,
        &format!(
            "{}\narchive: {}\n",
            crate::broker::tombstone::TOMBSTONE_HEADER,
            archive.display()
        ),
    )
    .unwrap();
    let error = assert_refused_as_unknown(&broker, &worktree);
    assert!(error.contains("Correct the `archive:` line"), "{error}");
    // The other way it names: the tombstone moved aside.
    std::fs::rename(&worktree, worktree.with_file_name("tombstone-aside")).unwrap();
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    assert!(worktree.join("notes.txt").is_file());
}

/// An archive proven gone (removed from a directory that is still there)
/// leaves the branch, as documented. A failed recreation puts the
/// tombstone back as it was, and a missing branch never takes it.
/// Mutations caught: refusing a proven-gone archive, not putting the
/// tombstone back, asking for the branch after the tombstone is gone.
#[test]
fn a_proven_gone_archive_comes_back_from_the_branch_or_keeps_the_tombstone() {
    let (_owner, _storage, mut broker) = fixture();
    let (session, worktree, head) = retired_with_archive(&mut broker, "archive gone");
    std::fs::remove_dir_all(broker.newest_recovery_archive(session.id).unwrap()).unwrap();
    let note = note_at(&worktree);
    let root = broker.main_root().to_path_buf();
    recreate_branch(&broker, &session, &head);
    // Checked out elsewhere: Git refuses a second checkout of it.
    let elsewhere = root.with_file_name("elsewhere");
    let at = elsewhere.to_string_lossy().into_owned();
    git(&root, &["worktree", "add", &at, &session.branch]);
    let error = broker
        .recreate_retired_checkout(&worktree)
        .unwrap_err()
        .to_string();
    assert!(error.contains("cannot recreate"), "{error}");
    assert_eq!(note_at(&worktree), note);
    git(&root, &["worktree", "remove", "--force", &at]);
    // Missing.
    git(&root, &["branch", "-m", &session.branch, "aside"]);
    let error = broker
        .recreate_retired_checkout(&worktree)
        .unwrap_err()
        .to_string();
    assert!(error.contains("no longer exists"), "{error}");
    assert_eq!(note_at(&worktree), note);
    git(&root, &["branch", "-m", "aside", &session.branch]);
    assert!(broker.recreate_retired_checkout(&worktree).unwrap());
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]).trim(), head);
    assert!(!worktree.join("notes.txt").exists());
}
