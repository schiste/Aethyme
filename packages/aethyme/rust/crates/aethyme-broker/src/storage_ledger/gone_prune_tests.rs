//! Records of repositories that are gone leave the three ledgers; nothing
//! that could still matter does.

use std::fs;
use std::path::Path;

use super::gone_prune::{MAX_REMOVALS_PER_PASS, MIN_RECORD_AGE_MS, prune_pass};
use super::{CHECKOUTS_DIRECTORY, RECOVERY_ARCHIVE_USAGE_DIRECTORY, SESSION_SCRATCH_DIRECTORY};

const NOW: i64 = 1_800_000_000_000;
const OLD: i64 = NOW - MIN_RECORD_AGE_MS - 1_000;

/// Write the repository's record into the three ledgers, observed at `at`.
fn record(host: &Path, repository: &Path, at: i64) -> String {
    use sha2::Digest as _;
    let repository = repository.display().to_string();
    let name = format!("{:x}.json", sha2::Sha256::digest(repository.as_bytes()));
    for (directory, key) in [
        (CHECKOUTS_DIRECTORY, "counts"),
        (SESSION_SCRATCH_DIRECTORY, "usage"),
        (RECOVERY_ARCHIVE_USAGE_DIRECTORY, "usage"),
    ] {
        fs::create_dir_all(host.join(directory)).unwrap();
        let body = serde_json::json!({ "repository": repository, key: { "observed_at_ms": at } });
        fs::write(host.join(directory).join(&name), body.to_string()).unwrap();
    }
    name
}

fn present(host: &Path, name: &str) -> [bool; 3] {
    [
        CHECKOUTS_DIRECTORY,
        SESSION_SCRATCH_DIRECTORY,
        RECOVERY_ARCHIVE_USAGE_DIRECTORY,
    ]
    .map(|directory| host.join(directory).join(name).exists())
}

#[test]
fn a_vanished_old_repository_is_pruned_from_all_three_ledgers_and_its_lock() {
    let dir = tempfile::tempdir().unwrap();
    let host = dir.path().join("host");
    let volumes = dir.path().join("Volumes");
    fs::create_dir_all(&volumes).unwrap();
    let gone = dir.path().join("gone/repository");
    let name = record(&host, &gone, OLD);
    let lock = crate::broker::retirement_lane_lock_path(&host, &gone);
    fs::write(&lock, "").unwrap();
    assert_eq!(prune_pass(&host, (NOW, &volumes)), 1);
    assert_eq!(present(&host, &name), [false; 3]);
    assert!(!lock.exists());
}

#[test]
fn a_recent_or_an_existing_repository_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let host = dir.path().join("host");
    let volumes = dir.path().join("Volumes");
    fs::create_dir_all(&volumes).unwrap();
    let recent = record(&host, &dir.path().join("recent"), NOW - 1_000);
    let live = dir.path().join("live");
    fs::create_dir_all(&live).unwrap();
    let existing = record(&host, &live, OLD);
    assert_eq!(prune_pass(&host, (NOW, &volumes)), 0);
    assert_eq!(present(&host, &recent), [true; 3]);
    assert_eq!(present(&host, &existing), [true; 3]);
}

#[test]
fn a_repository_on_an_unmounted_volume_is_kept_and_a_mounted_one_pruned() {
    let dir = tempfile::tempdir().unwrap();
    let host = dir.path().join("host");
    let volumes = dir.path().join("Volumes");
    fs::create_dir_all(volumes.join("Mounted")).unwrap();
    let unmounted = record(&host, &volumes.join("T7/repository"), OLD);
    let mounted = record(&host, &volumes.join("Mounted/repository"), OLD);
    assert_eq!(prune_pass(&host, (NOW, &volumes)), 1);
    assert_eq!(present(&host, &unmounted), [true; 3]);
    assert_eq!(present(&host, &mounted), [false; 3]);
}

#[test]
fn a_surviving_worktree_root_keeps_the_record_and_a_pass_is_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let host = dir.path().join("host");
    let volumes = dir.path().join("Volumes");
    fs::create_dir_all(&volumes).unwrap();
    let root = dir.path().join("worktrees");
    fs::create_dir_all(&root).unwrap();
    let repository = dir.path().join("gone");
    let name = record(&host, &repository, OLD);
    let path = host.join(CHECKOUTS_DIRECTORY).join(&name);
    let body = serde_json::json!({
        "repository": repository.display().to_string(),
        "counts": { "observed_at_ms": OLD, "worktree_root": root.display().to_string() },
    });
    fs::write(&path, body.to_string()).unwrap();
    assert_eq!(prune_pass(&host, (NOW, &volumes)), 0);
    assert_eq!(present(&host, &name), [true; 3]);
    for index in 0..MAX_REMOVALS_PER_PASS + 5 {
        record(&host, &dir.path().join(format!("fixture-{index}")), OLD);
    }
    assert_eq!(prune_pass(&host, (NOW, &volumes)), MAX_REMOVALS_PER_PASS);
    assert_eq!(prune_pass(&host, (NOW, &volumes)), 5);
}
