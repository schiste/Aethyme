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
            if path.is_dir() {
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
