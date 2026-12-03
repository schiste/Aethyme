use super::*;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;

const DAY: Duration = Duration::from_secs(24 * 3600);
const BUDGET: Duration = Duration::from_secs(30);

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn repository() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    // A canonical root: the macOS temp directory is behind a symlink.
    let root = dir.path().canonicalize().unwrap();
    git(&root, &["init", "--quiet"]);
    (dir, root)
}

fn age(path: &Path, age: Duration) {
    std::fs::File::open(path)
        .unwrap()
        .set_modified(SystemTime::now() - age)
        .unwrap();
}

/// An rr-cache entry `<id>/` holding `files`, every file aged `age`.
fn entry(cache: &Path, id: char, files: &[&str], old: Duration) -> PathBuf {
    let path = cache.join(id.to_string().repeat(40));
    std::fs::create_dir_all(&path).unwrap();
    for name in files {
        std::fs::write(path.join(name), b"conflict text").unwrap();
        age(&path.join(name), old);
    }
    age(&path, old);
    path
}

fn remove(cache: &Path) -> (RuleSummary, u64) {
    remove_stale_entries(
        cache,
        SystemTime::now(),
        DISABLED_MIN_AGE,
        100,
        &BTreeSet::new(),
        Instant::now() + BUDGET,
        &mut |_| true,
        &mut |_| {},
    )
}

#[test]
fn disabled_rerere_removes_an_old_entry_and_keeps_a_recent_one() {
    let dir = tempfile::tempdir().unwrap();
    let old = entry(dir.path(), 'a', &["preimage", "postimage"], DAY * 3);
    let recent = entry(dir.path(), 'b', &["preimage"], Duration::from_secs(3600));
    // One young file keeps the whole entry.
    let mixed = entry(dir.path(), 'c', &["preimage"], DAY * 9);
    std::fs::write(mixed.join("postimage"), b"fresh").unwrap();

    let (rule, bytes) = remove(dir.path());

    assert_eq!(rule.removed, 1, "{rule:?}");
    assert_eq!(rule.kept_by_reason.get("too_young"), Some(&2), "{rule:?}");
    assert_eq!(bytes, 2 * "conflict text".len() as u64);
    assert!(!old.exists() && recent.exists() && mixed.exists());
}

#[test]
fn a_pass_stops_at_its_cap_and_a_refusing_pacer_removes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    for id in ['a', 'b', 'c'] {
        entry(dir.path(), id, &["preimage"], DAY * 3);
    }
    let deadline = Instant::now() + BUDGET;
    let (rule, _) = remove_stale_entries(
        dir.path(),
        SystemTime::now(),
        DISABLED_MIN_AGE,
        2,
        &BTreeSet::new(),
        deadline,
        &mut |_| true,
        &mut |_| {},
    );
    assert_eq!(rule.removed, 2, "{rule:?}");
    assert_eq!(rule.kept_by_reason.get("pass_cap"), Some(&1), "{rule:?}");

    let (rule, _) = remove_stale_entries(
        dir.path(),
        SystemTime::now(),
        DISABLED_MIN_AGE,
        10,
        &BTreeSet::new(),
        deadline,
        &mut |_| false,
        &mut |_| {},
    );
    assert_eq!(rule.removed, 0, "{rule:?}");
    assert_eq!(rule.kept_by_reason.get("paced"), Some(&1), "{rule:?}");
}

#[test]
fn foreign_entries_and_links_are_never_removed() {
    let dir = tempfile::tempdir().unwrap();
    let foreign = dir.path().join("not-an-object-id");
    std::fs::create_dir_all(&foreign).unwrap();
    age(&foreign, DAY * 30);
    let target = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(target.path(), dir.path().join("d".repeat(40))).unwrap();

    let (rule, _) = remove(dir.path());

    assert_eq!(rule.removed, 0, "{rule:?}");
    assert!(foreign.exists() && target.path().exists());
    assert_eq!(rule.kept_by_reason.get("foreign_entry"), Some(&1));
    assert_eq!(rule.kept_by_reason.get("not_a_directory"), Some(&1));
}

fn later() -> Instant {
    Instant::now() + BUDGET
}

fn merge_rr(dir: &Path, text: &[u8]) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("MERGE_RR"), text).unwrap();
}

#[test]
fn merge_rr_ids_are_collected_from_every_worktree_including_variants() {
    let (_dir, root) = repository();
    let common = root.join(".git");
    assert_eq!(merge_rr_ids(&common, later()), Ok(BTreeSet::new()));

    let a = "a".repeat(40);
    let b = "b".repeat(64);
    let c = "c".repeat(40);
    merge_rr(
        &common,
        format!("{a}\tfile one.txt\0{b}.2\tdir/two.txt\0").as_bytes(),
    );
    merge_rr(
        &common.join("worktrees/feature"),
        format!("{c}\tx\0").as_bytes(),
    );
    // An empty file, and one marker without a MERGE_RR, add nothing.
    merge_rr(&common.join("worktrees/empty"), b"");
    std::fs::create_dir_all(common.join("worktrees/rebasing/rebase-merge")).unwrap();

    let ids = merge_rr_ids(&common, later()).unwrap();
    assert_eq!(ids, BTreeSet::from([a, b, c]));
}

#[test]
fn an_unparsable_or_unreadable_merge_rr_is_an_error() {
    let (_dir, root) = repository();
    let common = root.join(".git");
    for bad in [
        &b"not-an-id\tpath\0"[..],
        b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa path\0",
        b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\tpath",
    ] {
        merge_rr(&common.join("worktrees/feature"), bad);
        assert_eq!(
            merge_rr_ids(&common, later()),
            Err(MergeRrError::Unreadable),
            "{bad:?}"
        );
    }
    // A directory where the file should be cannot be read.
    let linked = common.join("worktrees/feature");
    std::fs::remove_file(linked.join("MERGE_RR")).unwrap();
    std::fs::create_dir(linked.join("MERGE_RR")).unwrap();
    assert_eq!(
        merge_rr_ids(&common, later()),
        Err(MergeRrError::Unreadable)
    );
    assert_eq!(MergeRrError::Unreadable.reason(), "merge_rr_unreadable");
}

#[test]
fn an_expired_scan_budget_is_incomplete() {
    let (_dir, root) = repository();
    assert_eq!(
        merge_rr_ids(&root.join(".git"), Instant::now()),
        Err(MergeRrError::Incomplete)
    );
}

#[test]
fn an_entry_a_worktree_merge_rr_references_is_kept_beside_a_removed_one() {
    let (_dir, root) = repository();
    let common = root.join(".git");
    let cache = common.join("rr-cache");
    let used = entry(&cache, 'a', &["preimage"], DAY * 40);
    let unused = entry(&cache, 'b', &["preimage"], DAY * 40);
    let linked = common.join("worktrees/feature");
    merge_rr(
        &linked,
        format!("{}\tconflicted.txt\0", "a".repeat(40)).as_bytes(),
    );
    // An abandoned merge in progress does not stop the pass.
    std::fs::write(linked.join("MERGE_HEAD"), "0".repeat(40)).unwrap();

    let protected = merge_rr_ids(&common, later()).unwrap();
    let (rule, _) = remove_stale_entries(
        &cache,
        SystemTime::now(),
        DISABLED_MIN_AGE,
        100,
        &protected,
        later(),
        &mut |_| true,
        &mut |_| {},
    );

    assert_eq!(rule.removed, 1, "{rule:?}");
    assert_eq!(rule.kept_by_reason.get("protected_by_merge_rr"), Some(&1));
    assert!(used.exists() && !unused.exists());
}

#[test]
fn the_setting_follows_git_config() {
    let (_dir, root) = repository();
    assert_eq!(
        rerere_setting(&root, BUDGET),
        Some(Rerere::Enabled),
        "unset"
    );
    git(&root, &["config", "rerere.enabled", "false"]);
    assert_eq!(rerere_setting(&root, BUDGET), Some(Rerere::Disabled));
    git(&root, &["config", "rerere.enabled", "true"]);
    assert_eq!(rerere_setting(&root, BUDGET), Some(Rerere::Enabled));
    git(&root, &["config", "rerere.enabled", "no"]);
    assert_eq!(rerere_setting(&root, BUDGET), Some(Rerere::Disabled));
}

#[test]
fn enabled_rerere_follows_gits_resolved_and_unresolved_windows() {
    let (_dir, root) = repository();
    git(&root, &["config", "rerere.enabled", "true"]);
    let cache = root.join(".git/rr-cache");
    let resolved_old = entry(&cache, 'a', &["preimage", "postimage"], DAY * 61);
    let resolved_new = entry(&cache, 'b', &["preimage", "postimage"], DAY * 30);
    let unresolved_old = entry(&cache, 'c', &["preimage"], DAY * 16);
    let unresolved_new = entry(&cache, 'd', &["preimage"], DAY * 5);

    let rule = gc_with_git(&root, &cache, BUDGET);

    assert_eq!(rule.removed, 2, "{rule:?}");
    assert!(!resolved_old.exists() && !unresolved_old.exists());
    assert!(resolved_new.exists() && unresolved_new.exists());
}

#[test]
fn enabled_rerere_honours_the_gc_settings() {
    let (_dir, root) = repository();
    git(&root, &["config", "rerere.enabled", "true"]);
    git(&root, &["config", "gc.rerereResolved", "10"]);
    git(&root, &["config", "gc.rerereUnresolved", "3"]);
    let cache = root.join(".git/rr-cache");
    let resolved = entry(&cache, 'a', &["preimage", "postimage"], DAY * 11);
    let unresolved = entry(&cache, 'b', &["preimage"], DAY * 4);
    let kept = entry(&cache, 'c', &["preimage"], DAY * 2);

    let rule = gc_with_git(&root, &cache, BUDGET);

    assert_eq!(rule.removed, 2, "{rule:?}");
    assert!(!resolved.exists() && !unresolved.exists() && kept.exists());
}

#[test]
fn a_worktree_config_enabling_rerere_makes_the_repository_enabled() {
    let (_dir, root) = repository();
    let common = root.join(".git");
    git(&root, &["config", "rerere.enabled", "false"]);
    let linked = common.join("worktrees/feature");
    std::fs::create_dir_all(&linked).unwrap();
    std::fs::write(
        linked.join("config.worktree"),
        "[rerere]\n\tenabled = true\n",
    )
    .unwrap();

    // Without the extension the file is not read by Git: still disabled.
    assert!(!worktree_enables_rerere(&root, &common, BUDGET));
    git(&root, &["config", "extensions.worktreeConfig", "true"]);
    assert!(worktree_enables_rerere(&root, &common, BUDGET));

    std::fs::write(
        linked.join("config.worktree"),
        "[rerere]\n\tenabled = false\n",
    )
    .unwrap();
    assert!(!worktree_enables_rerere(&root, &common, BUDGET));
}

#[test]
fn a_worktree_config_include_is_followed() {
    let (_dir, root) = repository();
    let common = root.join(".git");
    git(&root, &["config", "rerere.enabled", "false"]);
    git(&root, &["config", "extensions.worktreeConfig", "true"]);
    let linked = common.join("worktrees/feature");
    std::fs::create_dir_all(&linked).unwrap();
    std::fs::write(linked.join("extra.cfg"), "[rerere]\n\tenabled = true\n").unwrap();
    std::fs::write(
        linked.join("config.worktree"),
        "[include]\n\tpath = extra.cfg\n",
    )
    .unwrap();

    assert!(worktree_enables_rerere(&root, &common, BUDGET));
}

#[test]
fn an_unreadable_worktree_config_counts_as_enabled() {
    let (_dir, root) = repository();
    let common = root.join(".git");
    git(&root, &["config", "rerere.enabled", "false"]);
    git(&root, &["config", "extensions.worktreeConfig", "true"]);
    let linked = common.join("worktrees/feature");
    std::fs::create_dir_all(&linked).unwrap();
    std::fs::write(linked.join("config.worktree"), "[rerere\n\tbroken").unwrap();
    assert!(worktree_enables_rerere(&root, &common, BUDGET));

    // A readable file that does not set the key stays disabled.
    std::fs::write(linked.join("config.worktree"), "[user]\n\tname = x\n").unwrap();
    assert!(!worktree_enables_rerere(&root, &common, BUDGET));
}
