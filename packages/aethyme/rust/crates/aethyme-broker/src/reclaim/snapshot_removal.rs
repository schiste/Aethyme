//! Pruning old review snapshots.

use super::*;

/// A review snapshot older than this authorizes nothing anyone still needs.
const SNAPSHOT_MAX_AGE: Duration = Duration::from_secs(7 * 86_400);

/// A snapshot older than this whose one-worktree scope is gone is stale.
const SNAPSHOT_SCOPE_GONE_AGE: Duration = Duration::from_secs(86_400);

/// Snapshots one save removes at most, and the time it may spend.
pub(crate) const SNAPSHOT_PRUNE_MAX: usize = 256;

pub(crate) const SNAPSHOT_PRUNE_BUDGET: Duration = Duration::from_secs(5);

/// Remove review snapshots (`.aethyme-reclaim-plan-<64 hex>.json`, regular
/// files only; never the size cache, the in-flight marker or a temporary,
/// whose names are not a digest) from `root` that are older than
/// [`SNAPSHOT_MAX_AGE`], or older than [`SNAPSHOT_SCOPE_GONE_AGE`] and scoped
/// to a worktree that no longer exists. At most `max` removals, until
/// `deadline`, never `keep`. Returns how many were removed.
pub(crate) fn prune_review_snapshots(
    root: &Path,
    now: std::time::SystemTime,
    deadline: Instant,
    max: usize,
    keep: Option<&Path>,
) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries {
        if removed >= max || Instant::now() >= deadline {
            break;
        }
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let Some(digest) = name
            .to_str()
            .and_then(|name| name.strip_prefix(RECLAIM_PLAN_FILENAME_PREFIX))
            .and_then(|rest| rest.strip_suffix(RECLAIM_PLAN_FILENAME_SUFFIX))
        else {
            continue;
        };
        let path = entry.path();
        if !is_reclaim_plan_digest(digest) || keep == Some(path.as_path()) {
            continue;
        }
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.file_type().is_file() {
            continue;
        }
        let Some(age) = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
        else {
            continue;
        };
        let stale = age >= SNAPSHOT_MAX_AGE
            || (age >= SNAPSHOT_SCOPE_GONE_AGE
                && std::fs::read(&path)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<ReclaimPlanSnapshot>(&bytes).ok())
                    .and_then(|snapshot| snapshot.scope)
                    .is_some_and(|scope| {
                        matches!(
                            std::fs::symlink_metadata(&scope),
                            Err(error) if error.kind() == io::ErrorKind::NotFound
                        )
                    }));
        if stale && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}
