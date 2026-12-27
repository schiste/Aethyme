//! Inspecting the Git storage of a checkout.

use super::*;

/// Report categories independently of checkout cleanliness. Never classify these
/// trees as disposable artifacts: object reachability and conflict reuse have
/// different lifecycles from a closed worktree.
pub(super) fn inspect_git_storage(
    common: &Path,
    scan: crate::SizeScan,
    records: &mut crate::measurement::SizeRecords,
) -> Vec<StorageGitEntry> {
    inspect_git_storage_until(
        common,
        scan,
        records,
        Instant::now() + Duration::from_millis(250),
    )
}

pub(super) fn inspect_git_storage_until(
    common: &Path,
    scan: crate::SizeScan,
    records: &mut crate::measurement::SizeRecords,
    deadline: Instant,
) -> Vec<StorageGitEntry> {
    // One total budget, not a fresh allowance for each large Git directory.
    [
        ("objects", "objects", "Use coordinated non-pruning Git loose-object maintenance; never recursively delete objects."),
        ("rr-cache", "conflict_reuse", "Conflict-resolution history; retain active and recent records. Worktree cleanup does not expire it."),
        ("worktrees", "worktree_administration", "Retire through broker worktree cleanup; never remove registrations of live checkouts."),
        ("logs", "reflogs", "Recovery history; retained. Do not expire reflogs to satisfy a storage target."),
        ("aethyme-broker", "broker_git_state", "Broker coordination state; retained."),
    ]
    .into_iter()
    .map(|(name, category, maintenance)| {
        let path = common.join(name);
        let metadata = std::fs::symlink_metadata(&path);
        let missing = metadata.as_ref()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
        let real_directory = metadata.as_ref().is_ok_and(|metadata| metadata.is_dir());
        let record = if missing {
            records.record_usage(&path.to_string_lossy(), 0, Some(0), now_ms());
            records.get(&path.to_string_lossy())
        } else if !real_directory {
            // A symlink, wrong-kind path or failed stat is unknown, never a
            // freshly measured zero. Neither explicit nor recorded scans follow it.
            None
        } else if scan.measures() {
            crate::disk_headroom::directory_usage_bounded(&path, deadline).and_then(|usage| {
                records.record_usage(&path.to_string_lossy(), usage.bytes, Some(usage.inodes), now_ms());
                records.get(&path.to_string_lossy())
            })
        } else {
            records.get(&path.to_string_lossy())
        };
        let mut blockers = Vec::new();
        if category == "objects" && real_directory {
            let lock_path = path.join("maintenance.lock");
            match std::fs::symlink_metadata(&lock_path) {
                Ok(_) => blockers.push(format!(
                    "Git maintenance lock exists at {}; maintenance may skip without reclaiming space. Inspect its owner and use reviewed recovery; never infer success or delete it from age alone.",
                    lock_path.display()
                )),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
                Err(error) => blockers.push(format!("Git maintenance lock state is unknown: {error}")),
            }
        }
        StorageGitEntry {
            path,
            category: category.into(),
            estimated_bytes: record.map(|record| record.bytes),
            estimated_inodes: record.and_then(|record| record.inodes),
            measured_at_ms: record.map(|record| record.measured_at_ms),
            blockers,
            maintenance: maintenance.into(),
        }
    })
    .collect()
}
