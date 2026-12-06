use super::*;
use std::collections::BTreeMap;
use std::process::Command;

fn git_in(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = git_in(dir, args);
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

struct Fixture {
    _owner: tempfile::TempDir,
    root: PathBuf,
}

fn init(commit: bool) -> Fixture {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().canonicalize().unwrap().join("main");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "t"]);
    git(&root, &["config", "user.email", "t@t"]);
    if commit {
        write(&root, "tracked.txt", "baseline\n");
        write(&root, "dir/nested.txt", "nested\n");
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "initial"]);
    }
    Fixture {
        _owner: owner,
        root,
    }
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(120)
}

fn request(session_id: i64) -> SnapshotRequest {
    SnapshotRequest {
        session_id,
        close_reason: "closed".into(),
        orphan: None,
    }
}

fn take(root: &Path, session_id: i64) -> Snapshot {
    snapshot_checkout_at(root, &request(session_id), soon()).unwrap()
}

/// Every file of the checkout outside `.git`, by path, with its bytes.
fn tree_of(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.file_name().is_some_and(|name| name == ".git") {
                continue;
            }
            let relative = path.strip_prefix(base).unwrap().display().to_string();
            if std::fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink()
            {
                out.insert(
                    relative,
                    format!("symlink:{}", std::fs::read_link(&path).unwrap().display())
                        .into_bytes(),
                );
            } else if path.is_dir() {
                walk(base, &path, out);
            } else {
                out.insert(
                    path.strip_prefix(base).unwrap().display().to_string(),
                    std::fs::read(&path).unwrap(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// A fresh checkout of `head`, as a reuse would make one.
fn fresh_checkout(fixture: &Fixture, head: &str) -> PathBuf {
    let path = fixture.root.parent().unwrap().join("fresh");
    git(
        &fixture.root,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            path.to_str().unwrap(),
            head,
        ],
    );
    path
}

fn no_private_indexes(root: &Path) {
    let dir = GitRepo::discover(root)
        .unwrap()
        .git_common_dir()
        .unwrap()
        .join("aethyme-broker/indexes");
    let left = std::fs::read_dir(&dir)
        .map(|entries| entries.flatten().count())
        .unwrap_or(0);
    assert_eq!(left, 0, "private index files left in {}", dir.display());
}

/// Snapshot, restore into a fresh checkout and compare everything.
fn round_trip(fixture: &Fixture) -> (Snapshot, PathBuf) {
    round_trip_with(fixture, true)
}

/// `compare_index` is false for an unmerged index, which a snapshot keeps as
/// a raw blob instead of restoring.
fn round_trip_with(fixture: &Fixture, compare_index: bool) -> (Snapshot, PathBuf) {
    let original = tree_of(&fixture.root);
    let staged = git(&fixture.root, &["diff", "--cached", "--binary"]);
    let hash = GitRepo::discover(&fixture.root)
        .unwrap()
        .working_tree_hash()
        .ok();
    let snapshot = take(&fixture.root, 1);
    if let Some(hash) = hash {
        assert_eq!(snapshot.working_tree_hash, hash, "the recorded hash");
    }
    no_private_indexes(&fixture.root);
    let fresh = fresh_checkout(fixture, &snapshot.head);
    let report = restore_from_snapshot(&fresh, 1, soon()).unwrap();
    assert!(report.verified && !report.base_moved, "{report:?}");
    assert_eq!(tree_of(&fresh), original, "files are byte-exact");
    if compare_index {
        assert_eq!(git(&fresh, &["diff", "--cached", "--binary"]), staged);
    }
    (snapshot, fresh)
}

#[test]
fn round_trip_of_tracked_edits() {
    let fixture = init(true);
    write(&fixture.root, "tracked.txt", "edited\n");
    std::fs::remove_file(fixture.root.join("dir/nested.txt")).unwrap();
    let (snapshot, _) = round_trip(&fixture);
    assert!(!snapshot.reused && !snapshot.detached && !snapshot.unborn);
}

#[test]
fn round_trip_of_staged_edits_and_new_staged_files() {
    let fixture = init(true);
    write(&fixture.root, "tracked.txt", "staged\n");
    write(&fixture.root, "added.txt", "new and staged\n");
    git(&fixture.root, &["add", "tracked.txt", "added.txt"]);
    write(&fixture.root, "tracked.txt", "staged then edited again\n");
    git(&fixture.root, &["rm", "-q", "dir/nested.txt"]);
    round_trip(&fixture);
}

#[test]
fn round_trip_of_untracked_files() {
    let fixture = init(true);
    write(&fixture.root, "new/deep/file.bin", "untracked\n");
    write(&fixture.root, "with space.txt", "spaced\n");
    let (snapshot, _) = round_trip(&fixture);
    let message = git(
        &fixture.root,
        &["log", "-1", "--format=%B", &snapshot.envelope],
    );
    assert_ne!(
        message_field(&message, "untracked_commit").as_deref(),
        Some("none")
    );
    assert!(!snapshot.working_tree_hash.is_empty());
}

#[test]
fn a_clean_checkout_has_no_untracked_commit() {
    let fixture = init(true);
    let (snapshot, _) = round_trip(&fixture);
    let message = git(
        &fixture.root,
        &["log", "-1", "--format=%B", &snapshot.envelope],
    );
    assert_eq!(
        message_field(&message, "untracked_commit").as_deref(),
        Some("none")
    );
    let parents = git(
        &fixture.root,
        &["rev-list", "--parents", "-n1", &snapshot.worktree_commit],
    );
    assert_eq!(
        parents.split_whitespace().count(),
        3,
        "W, H and I only: {parents}"
    );
}

#[test]
fn round_trip_of_a_detached_head() {
    let fixture = init(true);
    write(&fixture.root, "second.txt", "second\n");
    git(&fixture.root, &["add", "."]);
    git(&fixture.root, &["commit", "-qm", "second"]);
    git(&fixture.root, &["checkout", "-q", "--detach", "HEAD~1"]);
    write(&fixture.root, "tracked.txt", "detached edit\n");
    let (snapshot, _) = round_trip(&fixture);
    assert!(snapshot.detached);
    let message = git(
        &fixture.root,
        &["log", "-1", "--format=%B", &snapshot.envelope],
    );
    assert!(message.contains("branch: detached"), "{message}");
}

#[test]
fn round_trip_of_an_unborn_head() {
    let fixture = init(false);
    write(&fixture.root, "staged.txt", "staged\n");
    git(&fixture.root, &["add", "staged.txt"]);
    write(&fixture.root, "loose.txt", "untracked\n");
    let original = tree_of(&fixture.root);
    let snapshot = take(&fixture.root, 1);
    assert!(snapshot.unborn);
    no_private_indexes(&fixture.root);
    // The empty-tree root the snapshot made is the base of a fresh checkout.
    git(
        &fixture.root,
        &["update-ref", "refs/heads/main", &snapshot.head],
    );
    let fresh = fresh_checkout(&fixture, &snapshot.head);
    let report = restore_from_snapshot(&fresh, 1, soon()).unwrap();
    assert!(report.verified, "{report:?}");
    assert_eq!(tree_of(&fresh), original);
    // `GitRepo::working_tree_hash` cannot hash a checkout whose HEAD tree is
    // empty (`add -u -- .` matches nothing); the snapshot's own helper can.
    assert_eq!(
        working_tree_hash_of(&fresh).unwrap(),
        snapshot.working_tree_hash
    );
}

fn conflicted(fixture: &Fixture) {
    git(&fixture.root, &["checkout", "-q", "-b", "other"]);
    write(&fixture.root, "tracked.txt", "other side\n");
    git(&fixture.root, &["commit", "-qam", "other"]);
    git(&fixture.root, &["checkout", "-q", "main"]);
    write(&fixture.root, "tracked.txt", "main side\n");
    git(&fixture.root, &["commit", "-qam", "main"]);
    assert!(!git_in(&fixture.root, &["merge", "other"]).status.success());
}

#[test]
fn round_trip_of_an_unmerged_index() {
    let fixture = init(true);
    conflicted(&fixture);
    let (snapshot, _) = round_trip_with(&fixture, false);
    assert!(snapshot.unmerged);
    let tree = git(
        &fixture.root,
        &["ls-tree", "-r", "--name-only", &snapshot.envelope],
    );
    assert!(tree.contains("git-state/index"), "{tree}");
    assert!(tree.contains("git-state/MERGE_HEAD"), "{tree}");
}

#[test]
fn round_trip_of_an_in_progress_merge_pins_merge_head() {
    let fixture = init(true);
    git(&fixture.root, &["checkout", "-q", "-b", "other"]);
    write(&fixture.root, "other.txt", "from other\n");
    git(&fixture.root, &["add", "."]);
    git(&fixture.root, &["commit", "-qm", "other"]);
    let other = git(&fixture.root, &["rev-parse", "HEAD"]);
    git(&fixture.root, &["checkout", "-q", "main"]);
    git(&fixture.root, &["merge", "--no-commit", "--no-ff", "other"]);
    let (snapshot, _) = round_trip(&fixture);
    let parents = git(
        &fixture.root,
        &["rev-list", "--parents", "-n1", &snapshot.envelope],
    );
    assert!(parents.contains(&other), "MERGE_HEAD pinned: {parents}");
    let tree = git(
        &fixture.root,
        &["ls-tree", "-r", "--name-only", &snapshot.envelope],
    );
    assert!(tree.contains("git-state/MERGE_HEAD"), "{tree}");
    assert!(tree.contains("git-state/logs/HEAD"), "{tree}");
}

#[test]
fn unpushed_commits_stay_reachable_after_the_branch_is_deleted() {
    let fixture = init(true);
    git(&fixture.root, &["checkout", "-q", "-b", "work"]);
    write(&fixture.root, "unpushed.txt", "only here\n");
    git(&fixture.root, &["add", "."]);
    git(&fixture.root, &["commit", "-qm", "unpushed"]);
    let unpushed = git(&fixture.root, &["rev-parse", "HEAD"]);
    write(&fixture.root, "tracked.txt", "dirty\n");
    let snapshot = take(&fixture.root, 7);
    git(&fixture.root, &["checkout", "-q", "main"]);
    git(&fixture.root, &["branch", "-D", "work"]);
    git(
        &fixture.root,
        &["reflog", "expire", "--expire=now", "--all"],
    );
    git(&fixture.root, &["gc", "-q", "--prune=now"]);
    assert!(
        git_in(&fixture.root, &["cat-file", "-e", &unpushed])
            .status
            .success()
    );
    let fresh = fresh_checkout(&fixture, &snapshot.head);
    restore_from_snapshot(&fresh, 7, soon()).unwrap();
    assert_eq!(
        std::fs::read_to_string(fresh.join("tracked.txt")).unwrap(),
        "dirty\n"
    );
}

#[test]
fn pins_are_chained_in_octopus_commits_of_at_most_64_parents() {
    let fixture = init(true);
    git(&fixture.root, &["checkout", "-q", "--detach"]);
    for index in 0..150 {
        git(
            &fixture.root,
            &["commit", "-q", "--allow-empty", "-m", &format!("c{index}")],
        );
    }
    let snapshot = take(&fixture.root, 1);
    assert!(snapshot.pins >= 140, "{}", snapshot.pins);
    let mut seen = std::collections::BTreeSet::new();
    let mut next = git(
        &fixture.root,
        &["rev-list", "--parents", "-n1", &snapshot.envelope],
    )
    .split_whitespace()
    .skip(2)
    .map(str::to_string)
    .collect::<Vec<_>>();
    while let Some(link) = next.pop() {
        let line = git(&fixture.root, &["rev-list", "--parents", "-n1", &link]);
        let parents = line.split_whitespace().skip(1).collect::<Vec<_>>();
        assert!(
            parents.len() <= PINS_PER_COMMIT,
            "{} parents",
            parents.len()
        );
        seen.insert(link);
        // The chain link is the first parent when a link has a predecessor.
        next.extend(
            parents
                .iter()
                .take(1)
                .map(|p| (*p).to_string())
                .filter(|p| {
                    git(&fixture.root, &["log", "-1", "--format=%s", p]) == "aethyme snapshot pins"
                }),
        );
    }
    assert!(seen.len() >= 3, "a chain of several links: {}", seen.len());
}

#[cfg(unix)]
#[test]
fn ignored_content_is_never_read() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = init(true);
    write(&fixture.root, ".gitignore", "secret/\n");
    git(&fixture.root, &["add", ".gitignore"]);
    git(&fixture.root, &["commit", "-qm", "ignore"]);
    write(&fixture.root, "secret/key", "never read\n");
    write(&fixture.root, "untracked.txt", "kept\n");
    let secret = fixture.root.join("secret");
    std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o000)).unwrap();
    let result = snapshot_checkout_at(&fixture.root, &request(1), soon());
    std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o755)).unwrap();
    let snapshot = result.expect("an unreadable ignored directory must not fail the snapshot");
    let listing = git(
        &fixture.root,
        &["ls-tree", "-r", "--name-only", &snapshot.envelope],
    );
    assert!(!listing.contains("secret"));
    let all = git(
        &fixture.root,
        &[
            "ls-tree",
            "-r",
            "--name-only",
            &format!("{}^3", snapshot.worktree_commit),
        ],
    );
    assert_eq!(
        all, "untracked.txt",
        "only the untracked file, never the ignored one"
    );
}

#[test]
fn an_expired_deadline_leaves_no_ref_and_no_private_index() {
    let fixture = init(true);
    write(&fixture.root, "loose.txt", "x\n");
    let error = snapshot_checkout_at(&fixture.root, &request(1), Instant::now()).unwrap_err();
    assert!(matches!(error, SnapshotError::Deadline), "{error}");
    assert!(
        !git_in(
            &fixture.root,
            &["rev-parse", "--verify", "--quiet", &snapshot_ref(1)]
        )
        .status
        .success()
    );
    no_private_indexes(&fixture.root);
}

#[cfg(unix)]
#[test]
fn a_deadline_that_expires_mid_snapshot_leaves_nothing() {
    let fixture = init(true);
    write(&fixture.root, ".gitattributes", "*.slow filter=slow\n");
    git(&fixture.root, &["add", ".gitattributes"]);
    git(&fixture.root, &["commit", "-qm", "attributes"]);
    git(
        &fixture.root,
        &["config", "filter.slow.clean", "sleep 30; cat"],
    );
    write(&fixture.root, "big.slow", "content\n");
    let started = Instant::now();
    let error = snapshot_checkout_at(
        &fixture.root,
        &request(1),
        Instant::now() + Duration::from_millis(1500),
    )
    .unwrap_err();
    assert!(matches!(error, SnapshotError::Deadline), "{error}");
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "the filter was stopped"
    );
    assert!(
        !git_in(
            &fixture.root,
            &["rev-parse", "--verify", "--quiet", &snapshot_ref(1)]
        )
        .status
        .success()
    );
    no_private_indexes(&fixture.root);
}

#[test]
fn a_dirty_submodule_is_refused_and_a_clean_one_is_not() {
    let fixture = init(true);
    let sub_origin = tempfile::tempdir().unwrap();
    let origin = sub_origin.path().canonicalize().unwrap();
    git(&origin, &["init", "-q", "-b", "main"]);
    write(&origin, "lib.txt", "lib\n");
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-qm", "lib"]);
    git(
        &fixture.root,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            origin.to_str().unwrap(),
            "vendor/lib",
        ],
    );
    git(&fixture.root, &["commit", "-qm", "add submodule"]);

    // At its recorded commit: fine.
    take(&fixture.root, 1);

    // Dirty: refused, nothing written.
    write(&fixture.root, "vendor/lib/lib.txt", "dirty\n");
    let error = snapshot_checkout_at(&fixture.root, &request(2), soon()).unwrap_err();
    assert!(
        matches!(&error, SnapshotError::SubmoduleUnsaved { paths } if paths == &["vendor/lib".to_string()]),
        "{error}"
    );
    assert_eq!(error.cause(), "submodule_unsaved");
    assert!(
        !git_in(
            &fixture.root,
            &["rev-parse", "--verify", "--quiet", &snapshot_ref(2)]
        )
        .status
        .success()
    );
    no_private_indexes(&fixture.root);
    git(&fixture.root.join("vendor/lib"), &["checkout", "--", "."]);

    // A commit only the submodule has: refused until it is on a remote.
    let sub = fixture.root.join("vendor/lib");
    git(&sub, &["config", "user.name", "t"]);
    git(&sub, &["config", "user.email", "t@t"]);
    write(&sub, "local.txt", "local only\n");
    git(&sub, &["add", "."]);
    git(&sub, &["commit", "-qm", "local"]);
    let error = snapshot_checkout_at(&fixture.root, &request(3), soon()).unwrap_err();
    assert!(
        matches!(error, SnapshotError::SubmoduleUnsaved { .. }),
        "{error}"
    );
}

#[test]
fn untracked_content_above_the_limit_names_paths_not_contents() {
    let fixture = init(true);
    write(&fixture.root, "small.txt", "tiny\n");
    for name in ["huge-a.bin", "huge-b.bin"] {
        let file = std::fs::File::create(fixture.root.join(name)).unwrap();
        file.set_len(UNTRACKED_MAX_BYTES / 2 + 1024).unwrap();
    }
    let error = snapshot_checkout_at(&fixture.root, &request(1), soon()).unwrap_err();
    match &error {
        SnapshotError::TooLarge { bytes, largest } => {
            assert!(*bytes > UNTRACKED_MAX_BYTES);
            assert_eq!(largest.len(), 3);
            assert!(largest[0].0.starts_with("huge-"));
        }
        other => panic!("{other}"),
    }
    assert_eq!(error.cause(), "too_large");
    assert!(!error.to_string().contains("tiny"));
    assert!(
        !git_in(
            &fixture.root,
            &["rev-parse", "--verify", "--quiet", &snapshot_ref(1)]
        )
        .status
        .success()
    );
    no_private_indexes(&fixture.root);
}

#[test]
fn an_unchanged_checkout_reuses_the_snapshot_and_a_change_makes_a_new_one() {
    let fixture = init(true);
    write(&fixture.root, "tracked.txt", "edited\n");
    write(&fixture.root, "loose.txt", "loose\n");
    let first = take(&fixture.root, 1);
    assert!(!first.reused);
    let second = take(&fixture.root, 1);
    assert!(second.reused, "{second:?}");
    assert_eq!(second.envelope, first.envelope);
    assert_eq!(second.worktree_commit, first.worktree_commit);
    write(&fixture.root, "loose.txt", "changed\n");
    let third = take(&fixture.root, 1);
    assert!(!third.reused);
    assert_ne!(third.envelope, first.envelope);
    assert_eq!(
        git(&fixture.root, &["rev-parse", &snapshot_ref(1)]),
        third.envelope
    );
    // A new commit with the same content is a new HEAD: not reused either.
    git(&fixture.root, &["commit", "-qam", "commit the edit"]);
    let fourth = take(&fixture.root, 1);
    assert!(!fourth.reused);
    no_private_indexes(&fixture.root);
}

#[test]
fn a_conflicting_restore_on_a_moved_base_reports_conflicted_and_keeps_the_ref() {
    let fixture = init(true);
    write(&fixture.root, "tracked.txt", "my edit\n");
    let snapshot = take(&fixture.root, 1);
    let base = snapshot.head.clone();
    // The base moves: the same line changes upstream.
    git(&fixture.root, &["checkout", "-q", "--", "."]);
    write(&fixture.root, "tracked.txt", "upstream edit\n");
    git(&fixture.root, &["commit", "-qam", "upstream"]);
    let moved = fresh_checkout(&fixture, "main");
    let error = restore_from_snapshot(&moved, 1, soon()).unwrap_err();
    assert!(matches!(error, RestoreError::Conflicted { .. }), "{error}");
    assert_eq!(
        git(&fixture.root, &["rev-parse", &snapshot_ref(1)]),
        snapshot.envelope
    );
    assert_ne!(git(&moved, &["rev-parse", "HEAD"]), base);

    // A non-conflicting edit applies on the new tip, unverifiable by hash.
    git(
        &fixture.root,
        &["worktree", "remove", "--force", moved.to_str().unwrap()],
    );
    git(&fixture.root, &["reset", "-q", "--hard", &base]);
    write(&fixture.root, "dir/nested.txt", "elsewhere\n");
    let other = take(&fixture.root, 2);
    git(&fixture.root, &["checkout", "-q", "--", "."]);
    write(&fixture.root, "added-upstream.txt", "x\n");
    git(&fixture.root, &["add", "."]);
    git(&fixture.root, &["commit", "-qm", "unrelated"]);
    let tip = fresh_checkout(&fixture, "main");
    let report = restore_from_snapshot(&tip, 2, soon()).unwrap();
    assert!(report.base_moved && !report.verified);
    assert_eq!(
        std::fs::read_to_string(tip.join("dir/nested.txt")).unwrap(),
        "elsewhere\n"
    );
    assert_eq!(other.head, base);
}

#[test]
fn restoring_without_a_snapshot_says_so() {
    let fixture = init(true);
    let error = restore_from_snapshot(&fixture.root, 99, soon()).unwrap_err();
    assert!(matches!(error, RestoreError::NoSnapshot), "{error}");
}

#[test]
fn an_orphaned_checkout_is_snapshotted_against_its_recorded_head() {
    let fixture = init(true);
    let head = git(&fixture.root, &["rev-parse", "HEAD"]);
    let orphan = fresh_checkout(&fixture, &head);
    write(&orphan, "tracked.txt", "orphan edit\n");
    write(&orphan, "loose.txt", "orphan loose\n");
    let common = GitRepo::discover(&fixture.root)
        .unwrap()
        .git_common_dir()
        .unwrap();
    // The registration is gone, the folder stays.
    let admin = common.join("worktrees");
    for entry in std::fs::read_dir(&admin).unwrap().flatten() {
        std::fs::remove_dir_all(entry.path()).unwrap();
    }
    let request = SnapshotRequest {
        session_id: 5,
        close_reason: "closed".into(),
        orphan: Some(Orphan {
            common_dir: common,
            head: head.clone(),
        }),
    };
    let snapshot = snapshot_checkout_at(&orphan, &request, soon()).unwrap();
    assert_eq!(snapshot.head, head);
    let untracked = git(
        &fixture.root,
        &["show", &format!("{}^3:loose.txt", snapshot.worktree_commit)],
    );
    assert_eq!(untracked, "orphan loose");
    let edited = git(
        &fixture.root,
        &["show", &format!("{}:tracked.txt", snapshot.worktree_commit)],
    );
    assert_eq!(edited, "orphan edit");
    no_private_indexes(&fixture.root);
}

fn assert_refused_cleanly(fixture: &Fixture, id: i64) -> SnapshotError {
    let error = snapshot_checkout_at(&fixture.root, &request(id), soon()).unwrap_err();
    assert!(
        !git_in(
            &fixture.root,
            &["rev-parse", "--verify", "--quiet", &snapshot_ref(id)]
        )
        .status
        .success(),
        "no ref after {error}"
    );
    no_private_indexes(&fixture.root);
    error
}

#[test]
fn an_untracked_nested_repository_is_refused_and_never_entered() {
    let fixture = init(true);
    let nested = fixture.root.join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    git(&nested, &["init", "-q", "-b", "main"]);
    write(&nested, "work.txt", "only here\n");
    // A hook-bearing config that would run if Git were started inside it.
    let marker = fixture.root.parent().unwrap().join("nested-marker");
    git(
        &nested,
        &[
            "config",
            "core.fsmonitor",
            &format!("touch {}; echo", marker.display()),
        ],
    );
    let error = assert_refused_cleanly(&fixture, 1);
    match &error {
        SnapshotError::NestedRepository { paths } => {
            assert!(paths.iter().any(|p| p.starts_with("nested")), "{paths:?}");
        }
        other => panic!("{other}"),
    }
    assert_eq!(error.cause(), "nested_repository");
    assert!(
        !marker.exists(),
        "Git must not run inside a nested repository"
    );
}

#[test]
fn assume_unchanged_and_skip_worktree_entries_are_refused() {
    let fixture = init(true);
    git(
        &fixture.root,
        &["update-index", "--assume-unchanged", "tracked.txt"],
    );
    write(&fixture.root, "tracked.txt", "edit git would not see\n");
    let error = assert_refused_cleanly(&fixture, 1);
    assert!(
        matches!(&error, SnapshotError::IndexFlags { paths } if paths == &["tracked.txt".to_string()]),
        "{error}"
    );
    git(
        &fixture.root,
        &["update-index", "--no-assume-unchanged", "tracked.txt"],
    );
    git(
        &fixture.root,
        &["update-index", "--skip-worktree", "dir/nested.txt"],
    );
    let error = assert_refused_cleanly(&fixture, 2);
    assert!(
        matches!(&error, SnapshotError::IndexFlags { paths } if paths == &["dir/nested.txt".to_string()]),
        "{error}"
    );
    assert_eq!(error.cause(), "index_flags");
}

#[test]
fn a_sparse_checkout_is_refused() {
    let fixture = init(true);
    git(
        &fixture.root,
        &["sparse-checkout", "set", "--no-cone", "tracked.txt"],
    );
    let error = assert_refused_cleanly(&fixture, 1);
    assert!(matches!(error, SnapshotError::IndexFlags { .. }), "{error}");
}

#[cfg(unix)]
#[test]
fn round_trip_of_symlinks_and_mode_changes() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = init(true);
    std::os::unix::fs::symlink("tracked.txt", fixture.root.join("untracked-link")).unwrap();
    std::os::unix::fs::symlink("missing-target", fixture.root.join("dangling")).unwrap();
    std::fs::set_permissions(
        fixture.root.join("tracked.txt"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let (_, fresh) = round_trip(&fixture);
    assert_eq!(
        std::fs::read_link(fresh.join("untracked-link")).unwrap(),
        Path::new("tracked.txt")
    );
    assert_eq!(
        std::fs::read_link(fresh.join("dangling")).unwrap(),
        Path::new("missing-target")
    );
    let mode = std::fs::metadata(fresh.join("tracked.txt"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111, "the executable bit comes back");
}

#[test]
fn round_trip_of_a_file_with_normalised_line_endings() {
    // Documented behaviour: content goes through the repository's own clean
    // and smudge rules, so with the attributes committed (as the checkout
    // that is restored into also has them) the files the session edited come
    // back byte-exact. Files it did not touch are written by the fresh
    // checkout's own smudge (CRLF here), as any checkout would.
    let fixture = init(true);
    write(&fixture.root, ".gitattributes", "*.txt text eol=crlf\n");
    git(&fixture.root, &["add", ".gitattributes"]);
    git(&fixture.root, &["commit", "-qm", "attributes"]);
    write(&fixture.root, "tracked.txt", "a\r\nb\r\n");
    write(&fixture.root, "loose.txt", "c\r\nd\r\n");
    let snapshot = take(&fixture.root, 1);
    assert_eq!(
        snapshot.working_tree_hash,
        GitRepo::discover(&fixture.root)
            .unwrap()
            .working_tree_hash()
            .unwrap()
    );
    let fresh = fresh_checkout(&fixture, &snapshot.head);
    let report = restore_from_snapshot(&fresh, 1, soon()).unwrap();
    assert!(report.verified, "{report:?}");
    assert_eq!(
        std::fs::read(fresh.join("tracked.txt")).unwrap(),
        b"a\r\nb\r\n"
    );
    assert_eq!(
        std::fs::read(fresh.join("loose.txt")).unwrap(),
        b"c\r\nd\r\n"
    );
}

#[cfg(unix)]
#[test]
fn round_trip_of_a_path_with_a_newline() {
    let fixture = init(true);
    write(&fixture.root, "odd\nname.txt", "newline in the name\n");
    write(&fixture.root, "tab\tname.txt", "tab in the name\n");
    round_trip(&fixture);
}

#[cfg(unix)]
#[test]
fn repository_fsmonitor_and_hooks_are_not_executed() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = init(true);
    let outside = fixture.root.parent().unwrap();
    let fsmonitor_marker = outside.join("fsmonitor-ran");
    let hook_marker = outside.join("hook-ran");
    let fsmonitor = outside.join("fsmonitor.sh");
    std::fs::write(
        &fsmonitor,
        format!(
            "#!/bin/sh\ntouch {}\nprintf '\\0'\n",
            fsmonitor_marker.display()
        ),
    )
    .unwrap();
    let hooks = outside.join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    for name in ["reference-transaction", "post-index-change"] {
        let hook = hooks.join(name);
        std::fs::write(
            &hook,
            format!("#!/bin/sh\ntouch {}\n", hook_marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::set_permissions(&fsmonitor, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(
        &fixture.root,
        &["config", "core.fsmonitor", fsmonitor.to_str().unwrap()],
    );
    git(
        &fixture.root,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );

    // The configuration is live: ordinary Git runs both.
    git(&fixture.root, &["status", "--porcelain"]);
    git(&fixture.root, &["update-ref", "refs/heads/probe", "HEAD"]);
    assert!(
        fsmonitor_marker.exists() && hook_marker.exists(),
        "the probe must be able to fire"
    );
    std::fs::remove_file(&fsmonitor_marker).unwrap();
    std::fs::remove_file(&hook_marker).unwrap();

    write(&fixture.root, "tracked.txt", "edited\n");
    write(&fixture.root, "loose.txt", "loose\n");
    take(&fixture.root, 1);
    assert!(!fsmonitor_marker.exists(), "fsmonitor ran");
    assert!(!hook_marker.exists(), "a hook ran");
}

#[test]
fn a_snapshot_keeps_its_own_budget_under_an_expired_outer_deadline() {
    // What `snapshot_before_removal_within` does: lift the caller's Git
    // deadline, so a spent or shared deadline neither starves the snapshot
    // nor is eaten by it.
    let fixture = init(true);
    write(&fixture.root, "loose.txt", "x\n");
    let _spent = crate::git::limit_git_until(Instant::now());
    assert!(matches!(
        snapshot_checkout_at(&fixture.root, &request(1), soon()),
        Err(SnapshotError::Deadline)
    ));
    let snapshot = crate::git::without_git_deadline(|| {
        snapshot_checkout_at(&fixture.root, &request(1), soon())
    })
    .unwrap();
    assert!(!snapshot.reused);
}

#[test]
fn a_lap_gives_a_snapshot_half_of_what_is_left_at_most_the_cap() {
    assert!(lap_budget(Instant::now() + Duration::from_secs(40)) <= Duration::from_secs(20));
    assert_eq!(
        lap_budget(Instant::now() + Duration::from_secs(3600)),
        SNAPSHOT_BUDGET
    );
    assert_eq!(lap_budget(Instant::now()), Duration::ZERO);
}

/// Failed snapshots leave a bounded sample of causes in the run's metric
/// row: at most five `{cause, message}` entries, in order, and no message
/// carries a path, an id or a file name.
#[test]
fn the_failure_sample_is_bounded_and_carries_no_path_or_id() {
    let recorder = crate::phase_telemetry::Recorder::default();
    {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        for attempt in 0..8 {
            SnapshotError::Io(format!(
                "cannot read /Users/someone/repo/file-{attempt}.txt: No space left (session 2659, commit 0123abcdef01)"
            ))
            .record_sample();
        }
        SnapshotError::SubmoduleUnsaved {
            paths: vec!["secret/submodule".into()],
        }
        .record_sample();
    }
    let attachments = recorder.attachments();
    let sample = attachments["checkout_snapshot_failure_sample"]
        .as_array()
        .expect("an array");
    assert_eq!(sample.len(), 5, "{sample:?}");
    for entry in sample {
        assert_eq!(entry["cause"], "io", "{entry}");
        let message = entry["message"].as_str().unwrap();
        for leaked in ["/Users", "someone", "file-", "2659", "0123abcdef01"] {
            assert!(!message.contains(leaked), "{message}");
        }
        assert!(message.contains("No space left"), "{message}");
        assert!(message.chars().count() <= 120, "{message}");
    }
    // Path-carrying causes say how many, never which.
    let named = SnapshotError::SubmoduleUnsaved {
        paths: vec!["secret/submodule".into(), "other".into()],
    }
    .sample_message();
    assert!(
        !named.contains("secret") && !named.contains("other"),
        "{named}"
    );
    // A recorded run with no recorder installed costs nothing and fails
    // nothing.
    SnapshotError::Deadline.record_sample();
}

/// `working_tree_hash_of` (index-seeded) against `GitRepo::working_tree_hash`
/// (a fresh index from HEAD, every tracked file re-read), on one checkout.
fn assert_hashes_agree(root: &Path, case: &str) -> String {
    let seeded = working_tree_hash_of(root).unwrap();
    let full = GitRepo::discover(root)
        .unwrap()
        .working_tree_hash()
        .unwrap();
    assert_eq!(seeded, full, "{case}");
    seeded
}

#[test]
fn the_index_seeded_hash_equals_the_full_hash_in_every_state() {
    let fixture = init(true);
    let root = &fixture.root;
    git(root, &["config", "core.hooksPath", "/dev/null"]);
    let clean = assert_hashes_agree(root, "clean");
    assert_eq!(clean, git(root, &["rev-parse", "HEAD^{tree}"]));

    // Tracked edit, unstaged.
    write(root, "tracked.txt", "edited, and longer\n");
    let edited = assert_hashes_agree(root, "unstaged edit");
    assert_ne!(edited, clean);
    // Staged, then edited again.
    git(root, &["add", "tracked.txt"]);
    write(root, "tracked.txt", "edited a third time\n");
    assert_hashes_agree(root, "staged then edited");
    git(root, &["checkout", "-q", "--", "tracked.txt"]);
    git(root, &["reset", "-q", "--hard"]);
    assert_eq!(assert_hashes_agree(root, "reset"), clean);

    // Untracked files, one inside a new directory.
    write(root, "new.txt", "new\n");
    write(root, "newdir/inner.txt", "inner\n");
    assert_ne!(assert_hashes_agree(root, "untracked"), clean);

    // A staged addition and a staged removal, files kept.
    git(root, &["add", "new.txt"]);
    git(root, &["rm", "-q", "--cached", "dir/nested.txt"]);
    assert_hashes_agree(root, "staged add and remove, files kept");
    // Deletions: staged and unstaged.
    std::fs::remove_file(root.join("new.txt")).unwrap();
    std::fs::remove_file(root.join("dir/nested.txt")).unwrap();
    assert_hashes_agree(root, "deleted after staging");
    git(root, &["reset", "-q", "--hard"]);
    std::fs::remove_file(root.join("tracked.txt")).unwrap();
    assert_ne!(assert_hashes_agree(root, "unstaged deletion"), clean);
    git(root, &["checkout", "-q", "--", "tracked.txt"]);

    // Mode changes, unstaged and staged.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = root.join("tracked.txt");
        let original = std::fs::metadata(&path).unwrap().permissions();
        let mut executable = original.clone();
        executable.set_mode(0o755);
        std::fs::set_permissions(&path, executable).unwrap();
        assert_ne!(assert_hashes_agree(root, "mode change"), clean);
        git(root, &["add", "tracked.txt"]);
        assert_hashes_agree(root, "staged mode change");
        std::fs::set_permissions(&path, original).unwrap();
        assert_hashes_agree(root, "staged mode change reverted on disk");
        git(root, &["reset", "-q", "--hard"]);
    }
    // Untracked leftovers (newdir) remain part of the hash.
    assert_ne!(assert_hashes_agree(root, "untracked leftovers"), clean);
}

/// A tracked, generated file that is gitignored and then staged as deleted
/// while it stays on disk: the index's tracked set no longer has it, HEAD's does.
fn staged_deleted_ignored(fixture: &Fixture) {
    let root = &fixture.root;
    write(root, "gen/out.txt", "generated\n");
    git(root, &["add", "-f", "gen/out.txt"]);
    git(root, &["commit", "-qm", "track generated"]);
    write(root, ".gitignore", "gen/\n");
    git(root, &["add", ".gitignore"]);
    git(root, &["rm", "-q", "--cached", "gen/out.txt"]);
    assert!(root.join("gen/out.txt").is_file());
}

/// An ignored file that is force-added: the index tracks it, HEAD does not.
fn force_added_ignored(fixture: &Fixture) {
    let root = &fixture.root;
    write(root, ".gitignore", "gen/\n");
    git(root, &["add", ".gitignore"]);
    write(root, "gen/out.txt", "generated\n");
    git(root, &["add", "-f", "gen/out.txt"]);
}

fn assert_snapshot_and_recheck_agree(fixture: &Fixture) {
    let root = &fixture.root;
    let first = take(root, 1);
    assert_eq!(
        working_tree_hash_of(root).unwrap(),
        first.working_tree_hash,
        "the recheck names the snapshot's tree"
    );
    let second = take(root, 1);
    assert!(second.reused, "{second:?}");
    assert_eq!(second.envelope, first.envelope);
    // An edit after the snapshot is still a mismatch.
    write(root, "tracked.txt", "edited after the snapshot\n");
    assert_ne!(working_tree_hash_of(root).unwrap(), first.working_tree_hash);
    let third = take(root, 1);
    assert!(!third.reused);
    assert_eq!(working_tree_hash_of(root).unwrap(), third.working_tree_hash);
    // Restore verification recomputes the same definition.
    let fresh = fresh_checkout(fixture, &third.head);
    let report = restore_from_snapshot(&fresh, 1, soon()).unwrap();
    assert!(report.verified && !report.base_moved, "{report:?}");
    no_private_indexes(root);
}

#[test]
fn the_recheck_hash_matches_the_snapshot_for_a_staged_deleted_ignored_file() {
    let fixture = init(true);
    staged_deleted_ignored(&fixture);
    assert_snapshot_and_recheck_agree(&fixture);
}

#[test]
fn the_recheck_hash_matches_the_snapshot_for_a_force_added_ignored_file() {
    let fixture = init(true);
    force_added_ignored(&fixture);
    assert_snapshot_and_recheck_agree(&fixture);
}

#[test]
fn the_recheck_hash_refuses_flagged_index_entries_like_the_snapshot() {
    let fixture = init(true);
    git(
        &fixture.root,
        &["update-index", "--assume-unchanged", "tracked.txt"],
    );
    assert!(matches!(
        working_tree_hash_of(&fixture.root),
        Err(SnapshotError::IndexFlags { .. })
    ));
}

/// Runs `body` once on the normal path and once with the file system treated
/// as untrusted, so the stat-stripped index copy is exercised everywhere.
fn on_both_stat_paths(body: impl Fn()) {
    body();
    FORCE_UNTRUSTED_STAT.with(|flag| flag.set(true));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(&body));
    FORCE_UNTRUSTED_STAT.with(|flag| flag.set(false));
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

fn still_held(root: &Path, snapshot: &Snapshot) -> bool {
    checkout_matches_snapshot(root, &snapshot.envelope, &snapshot.working_tree_hash).unwrap()
}

#[test]
fn an_intent_to_add_file_is_held_and_an_edit_after_the_snapshot_is_seen() {
    on_both_stat_paths(|| {
        let fixture = init(true);
        let root = &fixture.root;
        write(root, "added.txt", "content\n");
        git(root, &["add", "-N", "added.txt"]);
        let snapshot = take(root, 1);
        assert!(still_held(root, &snapshot));
        assert_eq!(
            working_tree_hash_of(root).unwrap(),
            snapshot.working_tree_hash
        );
        let held = git(
            root,
            &["ls-tree", "-r", "--name-only", &snapshot.worktree_commit],
        );
        assert!(held.contains("added.txt"), "{held}");
        write(root, "added.txt", "edited!\n");
        assert!(!still_held(root, &snapshot));
    });
}

#[test]
fn an_unmerged_index_matches_its_snapshot_until_resolved_on_either_stat_path() {
    on_both_stat_paths(|| {
        let fixture = init(true);
        let root = &fixture.root;
        conflicted(&fixture);
        let snapshot = take(root, 1);
        assert!(snapshot.unmerged);
        assert_eq!(
            working_tree_hash_of(root).unwrap(),
            snapshot.working_tree_hash
        );
        assert!(still_held(root, &snapshot));
        // Resolving a conflict in the index (not only the file) is a change.
        git(root, &["add", "tracked.txt"]);
        assert!(!still_held(root, &snapshot));
        write(root, "tracked.txt", "resolved differently!\n");
        assert_ne!(
            working_tree_hash_of(root).unwrap(),
            snapshot.working_tree_hash
        );
    });
}

#[test]
fn a_repository_config_cannot_blind_the_recheck_to_a_same_size_edit() {
    let fixture = init(true);
    let root = &fixture.root;
    git(root, &["config", "core.trustctime", "false"]);
    // An old modification time, so no entry is racily clean.
    let old = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    let set_mtime = |path: &str| {
        std::fs::File::options()
            .write(true)
            .open(root.join(path))
            .unwrap()
            .set_modified(old)
            .unwrap();
    };
    set_mtime("tracked.txt");
    git(root, &["update-index", "--really-refresh"]);
    let snapshot = take(root, 1);
    assert!(still_held(root, &snapshot));
    // Git compares the inode change time at the file system's own granularity,
    // and some Git builds compare whole seconds only: an edit in the same
    // second as the refresh would leave nothing for the recheck to see, with
    // or without the forced setting. Wait for the next second.
    std::thread::sleep(Duration::from_millis(1100));
    write(root, "tracked.txt", "BASELINE\n");
    set_mtime("tracked.txt");
    assert!(!still_held(root, &snapshot));
}

#[test]
fn an_edit_inside_a_submodule_after_the_snapshot_is_refused() {
    let fixture = init(true);
    let sub_origin = tempfile::tempdir().unwrap();
    let origin = sub_origin.path().canonicalize().unwrap();
    git(&origin, &["init", "-q", "-b", "main"]);
    write(&origin, "lib.txt", "lib\n");
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-qm", "lib"]);
    git(
        &fixture.root,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            origin.to_str().unwrap(),
            "vendor/lib",
        ],
    );
    git(&fixture.root, &["commit", "-qm", "add submodule"]);
    let snapshot = take(&fixture.root, 1);
    assert!(still_held(&fixture.root, &snapshot));
    write(&fixture.root, "vendor/lib/lib.txt", "dirty\n");
    let error = checkout_matches_snapshot(
        &fixture.root,
        &snapshot.envelope,
        &snapshot.working_tree_hash,
    )
    .unwrap_err();
    assert!(
        matches!(error, SnapshotError::SubmoduleUnsaved { .. }),
        "{error}"
    );
}

#[test]
fn staged_content_the_working_file_no_longer_shows_is_not_held() {
    let fixture = init(true);
    let root = &fixture.root;
    let snapshot = take(root, 1);
    assert!(still_held(root, &snapshot));
    write(root, "tracked.txt", "staged Y\n");
    git(root, &["add", "tracked.txt"]);
    write(root, "tracked.txt", "baseline\n");
    // The working tree is what it was; the index is not.
    assert_eq!(
        working_tree_hash_of(root).unwrap(),
        snapshot.working_tree_hash
    );
    assert!(!still_held(root, &snapshot));
    let again = take(root, 1);
    assert!(!again.reused, "{again:?}");
    assert!(still_held(root, &again));
}

#[test]
fn a_racy_stamp_that_reads_back_later_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("index");
    std::fs::write(&copy, b"x").unwrap();
    stamp_racy(&copy, |path| std::fs::metadata(path)?.modified()).unwrap();
    let later = std::time::UNIX_EPOCH + Duration::from_secs(5);
    let error = stamp_racy(&copy, |_| Ok(later)).unwrap_err();
    assert!(matches!(error, SnapshotError::Io(_)), "{error}");
}

#[test]
fn a_checkout_with_nothing_tracked_hashes_instead_of_failing_add() {
    let fixture = init(false);
    let empty = Ctx::new(&fixture.root, None).unwrap().empty_tree().unwrap();
    assert_eq!(working_tree_hash_of(&fixture.root).unwrap(), empty);
    write(&fixture.root, "loose.txt", "loose\n");
    assert_ne!(working_tree_hash_of(&fixture.root).unwrap(), empty);
}

#[test]
fn the_index_seeded_hash_sees_an_edit_in_the_index_write_second() {
    // Same size, modification time put back, and the file's mtime equal to
    // the index file's (a racily clean entry). Git re-reads such an entry
    // when the index copy keeps the original's timestamp.
    let fixture = init(true);
    let root = &fixture.root;
    let clean = assert_hashes_agree(root, "clean");
    let index = root.join(".git/index");
    let stamp = std::fs::metadata(&index).unwrap().modified().unwrap();
    write(root, "tracked.txt", "BASELINE\n");
    std::fs::File::options()
        .write(true)
        .open(root.join("tracked.txt"))
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    let changed = assert_hashes_agree(root, "racy edit");
    assert_ne!(changed, clean);
}

#[test]
fn the_snapshot_index_copy_keeps_the_original_timestamp() {
    let fixture = init(true);
    let root = &fixture.root;
    let ctx = Ctx::new(root, None).unwrap();
    let real = root.join(".git/index");
    let stamp = std::time::SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789);
    std::fs::File::options()
        .write(true)
        .open(&real)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    let original = std::fs::metadata(&real).unwrap().modified().unwrap();
    let copy = ctx.private_index("snapshot-test");
    copy_index_for_refresh(&ctx, &real, &copy).unwrap();
    let kept = std::fs::metadata(&copy).unwrap().modified().unwrap();
    assert_eq!(kept, original);
    // And a snapshot taken from it still stores a racy edit's content.
    write(root, "tracked.txt", "BASELINE\n");
    let snapshot = take(root, 41);
    assert_eq!(
        git(
            root,
            &["show", &format!("{}:tracked.txt", snapshot.worktree_commit)]
        ),
        "BASELINE"
    );
}

/// Manual benchmark: `AETHYME_SNAPSHOT_BENCH_REPO=<checkout> cargo test -p
/// aethyme-broker --lib snapshot_speed_benchmark -- --ignored --nocapture`.
/// Times the full hash against the index-seeded one, and a snapshot.
#[test]
#[ignore = "manual benchmark; needs AETHYME_SNAPSHOT_BENCH_REPO"]
fn snapshot_speed_benchmark() {
    let Some(repo) = std::env::var_os("AETHYME_SNAPSHOT_BENCH_REPO") else {
        return;
    };
    let root = PathBuf::from(repo);
    let timed = |label: &str, run: &dyn Fn() -> String| {
        let started = Instant::now();
        let value = run();
        println!("{label}: {:?} ({value})", started.elapsed());
        value
    };
    let full = || {
        GitRepo::discover(&root)
            .unwrap()
            .working_tree_hash()
            .unwrap()
    };
    let seeded = || working_tree_hash_of(&root).unwrap();
    let a = timed("full hash        ", &full);
    let b = timed("seeded hash      ", &seeded);
    let c = timed("seeded hash again", &seeded);
    assert_eq!(a, b);
    assert_eq!(b, c);
    let started = Instant::now();
    let snapshot = snapshot_checkout_at(&root, &request(990_001), soon()).unwrap();
    println!(
        "snapshot (created): {:?} reused={}",
        started.elapsed(),
        snapshot.reused
    );
    let started = Instant::now();
    let again = snapshot_checkout_at(&root, &request(990_001), soon()).unwrap();
    println!(
        "snapshot (again):   {:?} reused={}",
        started.elapsed(),
        again.reused
    );
    assert_eq!(snapshot.working_tree_hash, a);
}
