//! The bounded Git listings a cleanliness proof reads.

use super::*;

/// The in-progress and stash proof answers as `git rev-parse
/// --absolute-git-dir` plus `git stash list` did, in a primary
/// checkout and in a linked worktree, and keeps on an unresolvable `.git`.
#[cfg(unix)]
#[test]
fn in_progress_and_stash_proof_matches_the_git_child_answers() {
    let temporary = tempfile::tempdir().unwrap();
    let main = temporary.path().join("main");
    std::fs::create_dir_all(&main).unwrap();
    git(&main, &["init", "-q", "-b", "main"]);
    git(&main, &["config", "user.name", "Proof test"]);
    git(&main, &["config", "user.email", "proof@example.invalid"]);
    std::fs::write(main.join("file"), "one\n").unwrap();
    git(&main, &["add", "file"]);
    git(&main, &["commit", "-qm", "fixture"]);
    let linked = temporary.path().join("linked");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "topic",
            linked.to_str().unwrap(),
        ],
    );

    let old_reason = |worktree: &Path, branch: Option<&str>| -> Option<String> {
        let git_dir =
            crate::auto_cleanup::git(worktree, &["rev-parse", "--absolute-git-dir"]).unwrap();
        let git_dir = PathBuf::from(git_dir.trim());
        for (marker, what) in [
            ("MERGE_HEAD", "a merge"),
            ("CHERRY_PICK_HEAD", "a cherry-pick"),
            ("REVERT_HEAD", "a revert"),
            ("BISECT_LOG", "a bisect"),
            ("rebase-merge", "a rebase"),
            ("rebase-apply", "a rebase or am"),
        ] {
            if git_dir.join(marker).exists() {
                return Some(format!("{what} is in progress"));
            }
        }
        let stashes = crate::auto_cleanup::git(&main, &["stash", "list", "--format=%gs"]).unwrap();
        let branch = branch?;
        stashes
            .lines()
            .find(|line| {
                line.starts_with(&format!("WIP on {branch}:"))
                    || line.starts_with(&format!("On {branch}:"))
            })
            .map(|entry| format!("a stash was made on {branch}: {}", entry.trim()))
    };
    let age = |path: &Path| {
        if let Ok(file) = std::fs::File::options().write(true).open(path) {
            let old = std::time::SystemTime::now() - Duration::from_secs(60);
            file.set_modified(old).unwrap();
        }
    };
    let check = |label: &str| {
        for (worktree, branch) in [
            (&main, Some("main")),
            (&linked, Some("topic")),
            (&linked, None),
        ] {
            assert_eq!(
                in_progress_or_stash_reason(worktree, branch, &main).unwrap(),
                old_reason(worktree, branch),
                "{label}: {worktree:?} {branch:?}"
            );
        }
    };
    check("clean");
    check("clean again");

    // A stash on the primary checkout's branch, with files aged so the
    // answer is memoised, then a second one, then dropping both.
    std::fs::write(main.join("file"), "two\n").unwrap();
    git(&main, &["stash", "push", "-q"]);
    age(&main.join(".git/refs/stash"));
    age(&main.join(".git/logs/refs/stash"));
    check("one stash");
    check("one stash again");
    std::fs::write(main.join("file"), "three\n").unwrap();
    git(&main, &["checkout", "-q", "-b", "other"]);
    git(&main, &["stash", "push", "-q"]);
    age(&main.join(".git/refs/stash"));
    age(&main.join(".git/logs/refs/stash"));
    assert!(
        stash_made_on_branch(&main, "other").unwrap().is_some(),
        "a stash pushed after a memoised answer is seen"
    );
    check("two stashes");
    git(&main, &["stash", "clear"]);
    assert_eq!(stash_made_on_branch(&main, "other").unwrap(), None);
    check("cleared");

    // In-progress markers in the linked worktree's own git directory.
    let git_dir = checkout_git_dir_checked(&linked).unwrap().unwrap();
    std::fs::write(git_dir.join("MERGE_HEAD"), "0\n").unwrap();
    check("merge in progress");
    assert_eq!(
        in_progress_or_stash_reason(&linked, None, &main).unwrap(),
        Some("a merge is in progress".to_string())
    );
    std::fs::remove_file(git_dir.join("MERGE_HEAD")).unwrap();

    // The direct read is counted.
    let recorder = crate::phase_telemetry::Recorder::default();
    {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        in_progress_or_stash_reason(&linked, None, &main).unwrap();
    }
    assert!(
        recorder
            .totals()
            .1
            .contains_key("proof_git_dir_read_directly")
    );

    // An unresolvable checkout keeps (an error), as a failed rev-parse did.
    let missing = temporary.path().join("missing");
    std::fs::create_dir_all(&missing).unwrap();
    assert!(
        in_progress_or_stash_reason(&missing, None, &main).is_err(),
        "missing .git keeps"
    );
    std::fs::write(missing.join(".git"), "garbage\n").unwrap();
    assert!(
        in_progress_or_stash_reason(&missing, None, &main).is_err(),
        "malformed .git keeps"
    );
    std::fs::write(missing.join(".git"), "gitdir: ../no-such-gitdir\n").unwrap();
    assert!(
        in_progress_or_stash_reason(&missing, None, &main).is_err(),
        "dangling relative gitdir keeps"
    );
    std::fs::remove_file(missing.join(".git")).unwrap();
    std::os::unix::fs::symlink(temporary.path().join("no-such-dir"), missing.join(".git")).unwrap();
    assert!(
        in_progress_or_stash_reason(&missing, None, &main).is_err(),
        "dangling symlinked .git keeps"
    );
}

/// A proof-3 listing stops at the thread's Git deadline instead of
/// running past it (a spent deadline starts no Git at all, and the
/// cleanliness verdict is then an error, which every caller keeps), and
/// is timed as a Git child. Without a deadline it answers as before.
#[cfg(unix)]
#[test]
fn a_proof_listing_stops_at_the_active_git_deadline() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    let policy = AutoCleanupPolicy::default();

    let recorder = crate::phase_telemetry::Recorder::default();
    let (spent_listing, spent_verdict) = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        crate::git::with_git_deadline(std::time::Duration::ZERO, || {
            (
                crate::auto_cleanup::git(dir.path(), &["status", "--porcelain"]),
                uncommitted_reason(dir.path(), None, dir.path(), &policy),
            )
        })
    };
    let error = spent_listing.expect_err("a spent deadline starts no listing");
    assert!(error.contains("time budget"), "{error}");
    assert!(
        spent_verdict.is_err(),
        "a stopped listing is no verdict: {spent_verdict:?}"
    );
    let (_, counts) = recorder.totals();
    assert!(
        counts
            .get("proof_git_deadline_before_start")
            .copied()
            .unwrap_or(0)
            >= 2,
        "{counts:?}"
    );
    assert!(!counts.contains_key("subprocess_git"), "{counts:?}");

    let recorder = crate::phase_telemetry::Recorder::default();
    let verdict = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        crate::git::with_git_deadline(std::time::Duration::from_secs(600), || {
            uncommitted_reason(dir.path(), None, dir.path(), &policy)
        })
    };
    assert_eq!(verdict, Ok(None), "an empty repository is clean");
    let (_, counts) = recorder.totals();
    assert!(counts.contains_key("subprocess_git"), "{counts:?}");
    assert_eq!(
        counts.get("proof_uncommitted_check"),
        Some(&1),
        "{counts:?}"
    );
    assert_eq!(
        crate::auto_cleanup::git(dir.path(), &["status", "--porcelain"]),
        Ok(String::new())
    );
}

/// A shell script a proof-3 listing runs instead of Git (see
/// [`proof_git_seam_for_test`]); `release` is a file whose
/// creation lets a blocked script finish.
#[cfg(unix)]
fn proof_git_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    path
}

/// Whether `pid` still runs (a zombie waiting for its reaper does not).
#[cfg(unix)]
fn process_running(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    if unsafe { libc::kill(pid, 0) } != 0 {
        return false;
    }
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat
            .rsplit_once(')')
            .is_none_or(|(_, rest)| !rest.trim_start().starts_with('Z')),
        Err(_) => true,
    }
}

/// The records of a `status -z` listing: a rename's source field is
/// consumed with it, ignored entries and Finder metadata do not count,
/// and a record cut off mid-listing is not read.
#[test]
fn status_records_read_whole_records_only() {
    let listing = "R  new.txt\0old.txt\0!! target/\0?? .DS_Store\0 M src/lib.rs\0?? half";
    assert_eq!(
        status_records(listing),
        vec![
            ("R ", "new.txt"),
            ("!!", "target/"),
            ("??", ".DS_Store"),
            (" M", "src/lib.rs"),
        ]
    );
    assert_eq!(
        first_counting_record("!! target/\0?? .DS_Store\0 M a.rs\0", false),
        Some("a.rs".to_string())
    );
    assert_eq!(
        first_counting_record("!! target/\0?? .DS_Store\0", true),
        Some(".DS_Store".to_string())
    );
    assert_eq!(
        first_counting_record("!! target/\0?? x.txt", false),
        None,
        "a record not yet terminated is not read"
    );
}

/// The streamed early-stop check reads each byte once: a field cut off
/// mid-read is read when it completes, ignored entries and Finder
/// metadata never stop the listing, and a rename does.
#[test]
fn the_streamed_check_reads_each_field_once() {
    let mut scan = CountingRecordScan::new(false);
    let mut stdout = Vec::new();
    for chunk in [&b"!! tar"[..], b"get/\0?? .DS_", b"Store\0!! a.log\0"] {
        stdout.extend_from_slice(chunk);
        assert!(!scan.holds_counting_record(&stdout), "{stdout:?}");
    }
    assert_eq!(
        scan.scanned,
        stdout.len(),
        "every complete field was read exactly once"
    );
    let consumed = scan.scanned;
    stdout.extend_from_slice(b"?? notes");
    assert!(!scan.holds_counting_record(&stdout));
    assert_eq!(scan.scanned, consumed, "an unterminated field waits");
    stdout.extend_from_slice(b".txt\0");
    assert!(scan.holds_counting_record(&stdout));

    let mut strict = CountingRecordScan::new(true);
    assert!(strict.holds_counting_record(b"?? .DS_Store\0"));
    let mut renamed = CountingRecordScan::new(false);
    assert!(renamed.holds_counting_record(b"R  new.txt\0old.txt\0"));
}

/// A dirty checkout answers at its first record: the listing is stopped
/// there instead of being waited for (the script never finishes on its
/// own), and the reason says "at least 1".
#[cfg(unix)]
#[test]
fn a_dirty_listing_answers_at_its_first_record() {
    let dir = tempfile::tempdir().unwrap();
    let release = dir.path().join("release");
    let script = proof_git_script(
        dir.path(),
        "dirty.sh",
        &format!(
            "case \" $* \" in *\" status \"*) printf '?? notes.txt\\0'; while [ ! -e '{}' ]; do sleep 0.05; done;; *) exit 0;; esac",
            release.display()
        ),
    );
    let _seam = proof_git_seam_for_test(Some(script), None);
    let policy = AutoCleanupPolicy::default();
    // The deadline only turns a regression into a failure, not a hang.
    let (uncommitted, unclean) =
        crate::git::with_git_deadline(std::time::Duration::from_secs(600), || {
            (
                uncommitted_reason(dir.path(), None, dir.path(), &policy),
                unclean_reason(dir.path(), None, dir.path(), &policy),
            )
        });
    std::fs::write(&release, "").unwrap();
    for reason in [uncommitted, unclean] {
        assert_eq!(
            reason,
            Ok(Some(
                "at least 1 uncommitted or untracked path(s), first: notes.txt".into()
            ))
        );
    }
}

/// A stopped listing takes its whole process group with it: a child the
/// listing started (as a submodule `git status` would be) is not left
/// running.
#[cfg(unix)]
#[test]
fn a_stopped_listing_takes_its_process_group_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let release = dir.path().join("release");
    let pid_file = dir.path().join("child.pid");
    let script = proof_git_script(
        dir.path(),
        "group.sh",
        &format!(
            "sh -c 'while [ ! -e \"{release}\" ]; do sleep 0.05; done' &\necho $! > '{pid}.tmp' && mv '{pid}.tmp' '{pid}'\nprintf '?? notes.txt\\0'\nwhile [ ! -e '{release}' ]; do sleep 0.05; done",
            release = release.display(),
            pid = pid_file.display(),
        ),
    );
    let _seam = proof_git_seam_for_test(Some(script), None);
    let policy = AutoCleanupPolicy::default();
    let reason = crate::git::with_git_deadline(std::time::Duration::from_secs(600), || {
        uncommitted_reason(dir.path(), None, dir.path(), &policy)
    });
    let child: i32 = std::fs::read_to_string(&pid_file)
        .expect("the listing started its child before printing")
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 only checks that the process exists.
    let gone = unsafe { libc::kill(child, 0) } != 0;
    let running_where_visible = std::path::Path::new("/proc/self/stat")
        .exists()
        .then(|| process_running(child));
    std::fs::write(&release, "").unwrap();
    // Whether the group cleanup could prove the group gone or not, the
    // answer is never "clean".
    assert_ne!(reason, Ok(None));
    if reason.is_ok() {
        // An answer means the cleanup proved the group absent (`ESRCH`
        // for the group): its member was killed and reaped.
        assert!(gone, "the listing's child outlived it");
    } else if let Some(running) = running_where_visible {
        // An error may only mean a killed member still waited for its
        // reaper; where `/proc` shows that, it must not be running.
        assert!(!running, "the listing's child outlived it");
    }
}

/// A listing stopped at its deadline and one past its output limit are
/// errors, never "clean": every caller keeps on an error.
#[cfg(unix)]
#[test]
fn stopped_and_overlong_listings_are_no_verdict() {
    let dir = tempfile::tempdir().unwrap();
    let release = dir.path().join("release");
    let blocking = proof_git_script(
        dir.path(),
        "blocking.sh",
        &format!(
            "while [ ! -e '{}' ]; do sleep 0.05; done",
            release.display()
        ),
    );
    let policy = AutoCleanupPolicy::default();
    let stopped = {
        let _seam = proof_git_seam_for_test(Some(blocking), None);
        crate::git::with_git_deadline(std::time::Duration::from_millis(200), || {
            unclean_reason(dir.path(), None, dir.path(), &policy)
        })
    };
    std::fs::write(&release, "").unwrap();
    let error = stopped.expect_err("a listing that never finished is no verdict");
    assert!(error.contains("time budget"), "{error}");

    let overlong = proof_git_script(
        dir.path(),
        "overlong.sh",
        "i=0; while [ $i -lt 64 ]; do printf ' M file-%04d.txt\\0' $i; i=$((i+1)); done",
    );
    let _seam = proof_git_seam_for_test(Some(overlong), Some(64));
    let error =
        crate::auto_cleanup::git(dir.path(), &["status"]).expect_err("past the output limit");
    assert!(error.contains("output exceeded"), "{error}");
}
