use super::*;

use std::path::Path;
use std::process::Command;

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
    root: PathBuf,
    broker: crate::Broker,
}

fn fixture() -> Fixture {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().join("repository");
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Registration test"]);
    git(
        &root,
        &["config", "user.email", "registration@example.invalid"],
    );
    std::fs::write(root.join(".gitignore"), "/.aethyme/\n").unwrap();
    std::fs::write(root.join("base.txt"), "base\n").unwrap();
    git(&root, &["add", ".gitignore", "base.txt"]);
    git(&root, &["commit", "-qm", "fixture"]);
    aethyme_testkit::ensure_origin(&root);
    git(&root, &["remote", "set-head", "origin", "main"]);
    let storage = crate::test_storage::TestStorage::new();
    let broker = storage.open(&root).unwrap();
    Fixture {
        owner,
        _storage: storage,
        root,
        broker,
    }
}

impl Fixture {
    /// A detached worktree in a temporary folder, as a script makes one; its
    /// folder and its registration.
    fn scripted(&self, name: &str, work: impl FnOnce(&Path)) -> (PathBuf, PathBuf) {
        let folder = self.owner.path().join("tmp").join(name);
        git(
            &self.root,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                folder.to_str().unwrap(),
            ],
        );
        work(&folder);
        let registration = PathBuf::from(git(&folder, &["rev-parse", "--absolute-git-dir"]));
        (folder, registration)
    }

    /// [`Self::scripted`], with the folder deleted `hours` ago.
    fn dead(&self, name: &str, hours: u64, work: impl FnOnce(&Path)) -> PathBuf {
        let (folder, registration) = self.scripted(name, work);
        std::fs::remove_dir_all(folder).unwrap();
        age(&registration, hours);
        registration
    }

    fn prune(&self, cap: usize) -> RuleSummary {
        let rule = self
            .broker
            .prune_dead_worktree_registrations(cap, Instant::now() + Duration::from_secs(300));
        assert_eq!(rule.skipped, None, "{rule:?}");
        rule
    }

    fn assert_kept(&self, registration: &Path, reason: &str) {
        let rule = self.prune(100);
        assert_eq!(rule.kept_by_reason.get(reason), Some(&1), "{rule:?}");
        assert_eq!(rule.removed, 0, "{rule:?}");
        assert!(registration.join("gitdir").is_file(), "{reason}");
    }
}

/// Nothing in `registration` changed for `hours`.
fn age(registration: &Path, hours: u64) {
    let then = SystemTime::now() - Duration::from_secs(hours * 3_600);
    for name in ["gitdir", "HEAD", "index", "ORIG_HEAD", "logs/HEAD", "."] {
        if let Ok(file) = std::fs::File::open(registration.join(name)) {
            file.set_modified(then).unwrap();
        }
    }
}

#[test]
fn a_registration_whose_folder_is_gone_is_removed_and_live_ones_stay() {
    let fixture = fixture();
    let dead = fixture.dead("gone", 24, |_| {});
    let (live, live_registration) = fixture.scripted("live", |_| {});
    age(&live_registration, 24);

    let rule = fixture.prune(100);

    assert_eq!((rule.examined, rule.removed), (1, 1), "{rule:?}");
    assert!(!dead.exists());
    assert!(live.join("base.txt").is_file() && live_registration.is_dir());
    let listed = git(&fixture.root, &["worktree", "list", "--porcelain"]);
    assert!(!listed.contains("/gone"), "{listed}");
}

#[test]
fn a_young_or_locked_registration_or_a_present_folder_is_kept() {
    let young = fixture();
    let registration = young.dead("young", 1, |_| {});
    young.assert_kept(&registration, "young");

    let locked = fixture();
    let (folder, registration) = locked.scripted("locked", |_| {});
    git(
        &locked.root,
        &["worktree", "lock", folder.to_str().unwrap()],
    );
    std::fs::remove_dir_all(folder).unwrap();
    age(&registration, 24);
    locked.assert_kept(&registration, "locked");

    // Only the `.git` file is gone: Git calls it prunable, the files exist.
    let present = fixture();
    let (folder, registration) = present.scripted("present", |_| {});
    std::fs::remove_file(folder.join(".git")).unwrap();
    age(&registration, 24);
    present.assert_kept(&registration, "folder_present");
}

/// A folder on a volume that is not mounted is not "gone".
#[test]
fn an_unmounted_volume_never_reads_as_gone() {
    let fixture = fixture();
    let registration = fixture.dead("ejected", 24, |_| {});
    std::fs::write(
        registration.join("gitdir"),
        "/Volumes/aethyme-no-such-volume/work/.git\n",
    )
    .unwrap();
    age(&registration, 24);
    fixture.assert_kept(&registration, "volume_unmounted");

    // The same through a link to where the volume would be.
    let link = fixture.owner.path().join("link");
    std::os::unix::fs::symlink("/Volumes/aethyme-no-such-volume", &link).unwrap();
    assert_eq!(
        evidence::proven_gone(&link.join("work")),
        Err("volume_unmounted")
    );
    assert_eq!(
        evidence::proven_gone(&fixture.owner.path().join("a/b/c")),
        Ok(())
    );
}

#[test]
fn a_path_an_open_session_records_is_kept_until_it_closes() {
    let mut fixture = fixture();
    let session = fixture.broker.start_worktree("lost folder", None).unwrap();
    let folder = PathBuf::from(&session.worktree_path);
    let registration = PathBuf::from(git(&folder, &["rev-parse", "--absolute-git-dir"]));
    // The broker locks the worktrees it makes; that alone would keep it.
    if registration.join("locked").exists() {
        std::fs::remove_file(registration.join("locked")).unwrap();
    }
    std::fs::remove_dir_all(&folder).unwrap();
    age(&registration, 24);
    fixture.assert_kept(&registration, "open_session");
}

/// Commits, staged content and an unfinished operation that exist only in
/// the registration keep it; the same commit on a branch does not.
#[test]
fn what_exists_only_in_the_registration_keeps_it() {
    let commit = |folder: &Path| {
        std::fs::write(folder.join("work.txt"), "only here\n").unwrap();
        git(folder, &["add", "work.txt"]);
        git(folder, &["commit", "-qm", "only here"]);
    };
    let detached = fixture();
    let registration = detached.dead("commit", 24, commit);
    detached.assert_kept(&registration, "commits_on_no_ref");
    let head = std::fs::read_to_string(registration.join("HEAD")).unwrap();
    git(&detached.root, &["branch", "saved", head.trim()]);
    assert_eq!(detached.prune(100).removed, 1);
    assert!(!registration.exists());

    // HEAD went back to a landed commit; the reflog still names the work.
    let reset = fixture();
    let registration = reset.dead("reset", 24, |folder| {
        commit(folder);
        git(folder, &["reset", "-q", "--hard", "HEAD~1"]);
    });
    reset.assert_kept(&registration, "commits_on_no_ref");

    let staged = fixture();
    let registration = staged.dead("staged", 24, |folder| {
        std::fs::write(folder.join("staged.txt"), "staged\n").unwrap();
        git(folder, &["add", "staged.txt"]);
    });
    staged.assert_kept(&registration, "staged_changes");

    let bisecting = fixture();
    let registration = bisecting.dead("bisecting", 24, |folder| {
        git(folder, &["bisect", "start"]);
    });
    bisecting.assert_kept(&registration, "operation_in_progress");
}

#[test]
fn a_pass_stops_at_its_cap_and_the_next_one_goes_on() {
    let fixture = fixture();
    for name in ["one", "two", "three"] {
        fixture.dead(name, 24, |_| {});
    }
    let rule = fixture.prune(2);
    assert_eq!(rule.removed, 2, "{rule:?}");
    assert_eq!(rule.kept_by_reason.get("pass_cap"), Some(&1), "{rule:?}");
    assert_eq!(fixture.prune(2).removed, 1);
}

#[test]
fn a_held_lifecycle_claim_removes_nothing() {
    let fixture = fixture();
    let registration = fixture.dead("contended", 24, |_| {});
    let _held = fixture
        .broker
        .try_claim_worktree_lifecycle("test")
        .unwrap()
        .unwrap();
    let rule = fixture
        .broker
        .prune_dead_worktree_registrations(100, Instant::now() + Duration::from_secs(300));
    assert_eq!(rule.skipped.as_deref(), Some("lifecycle_busy"), "{rule:?}");
    assert!(registration.is_dir());
}

#[test]
fn the_lane_is_gated_and_can_be_turned_off() {
    let fixture = fixture();
    let first = fixture.dead("first", 24, |_| {});
    let config = fixture.root.join(".aethyme/config.toml");
    std::fs::write(
        &config,
        "[cleanup]\nprune_dead_worktree_registrations = false\n",
    )
    .unwrap();
    assert_eq!(fixture.broker.run_dead_worktree_registration_lane(), None);
    assert!(first.is_dir());

    std::fs::remove_file(config).unwrap();
    let rule = fixture
        .broker
        .run_dead_worktree_registration_lane()
        .expect("a pass runs");
    assert_eq!(rule.removed, 1, "{rule:?}");
    // Due again only after the gap.
    fixture.dead("second", 24, |_| {});
    assert_eq!(fixture.broker.run_dead_worktree_registration_lane(), None);
}
