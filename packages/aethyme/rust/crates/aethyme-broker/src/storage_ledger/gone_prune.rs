//! Dropping the per-repository ledger records of repositories that are gone.
//!
//! The retirement lane writes one record per repository into three ledgers
//! (checkout counts, session scratch, recovery archives), named by the SHA-256
//! of the repository root, and nothing ever removed one: on 2026-12-16 one
//! host held about 6,500 checkout records of which 12 named a real
//! repository, the rest test fixtures. A repository's records, and its
//! retirement lane lock when no lane holds it, go only when all of these
//! hold: the repository path does not exist, its recorded worktree root does
//! not exist, every record was observed over a week ago, and the volume
//! holding it is mounted (a path under an unmounted `/Volumes/<name>` is
//! kept: the drive may come back). One pass removes at most
//! [`MAX_REMOVALS_PER_PASS`] repositories. Span `storage_ledger_prune`; one
//! `storage_ledger_pruned_repository` occurrence per repository removed.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Records younger than this are kept, whatever their paths say.
pub const MIN_RECORD_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1_000;
/// Repositories removed in one pass; a larger backlog drains over passes.
pub const MAX_REMOVALS_PER_PASS: usize = 2_000;

const LEDGER_DIRECTORIES: [&str; 3] = [
    super::CHECKOUTS_DIRECTORY,
    super::SESSION_SCRATCH_DIRECTORY,
    super::RECOVERY_ARCHIVE_USAGE_DIRECTORY,
];

/// One record: the repository, when it was observed, its worktree root.
struct Seen {
    repository: String,
    observed_at_ms: i64,
    worktree_root: String,
}

fn inspect(path: &Path) -> Option<Seen> {
    let value: serde_json::Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let nested = |key: &str| {
        ["/counts/", "/usage/"]
            .iter()
            .find_map(|prefix| value.pointer(&format!("{prefix}{key}")))
    };
    Some(Seen {
        repository: value.get("repository")?.as_str()?.to_string(),
        observed_at_ms: nested("observed_at_ms")?.as_i64()?,
        worktree_root: nested("worktree_root")
            .and_then(|root| root.as_str())
            .unwrap_or_default()
            .to_string(),
    })
}

/// Whether `path` is gone for good: absent, and not merely on a volume that
/// is not mounted. `volumes` is the directory volumes mount under
/// (`/Volumes`); a path under a volume directory that does not exist is kept.
fn vanished(path: &str, volumes: &Path) -> bool {
    let path = Path::new(path);
    if !path.is_absolute() || !matches!(path.try_exists(), Ok(false)) {
        return false;
    }
    if let Ok(rest) = path.strip_prefix(volumes)
        && let Some(name) = rest.components().next()
        && !matches!(volumes.join(name).try_exists(), Ok(true))
    {
        return false;
    }
    // The first existing ancestor must be readable: an error is not "gone".
    path.ancestors()
        .skip(1)
        .find_map(|ancestor| ancestor.try_exists().ok().filter(|exists| *exists))
        .is_some()
}

/// Remove the repository's retirement lane lock unless a lane holds it.
fn remove_lane_lock(host_state: &Path, repository: &str) {
    let lock = crate::broker::retirement_lane_lock_path(host_state, Path::new(repository));
    if !matches!(lock.try_exists(), Ok(true)) {
        return;
    }
    if matches!(
        crate::checkout_trash::probe_catchup_lane_lock(&lock),
        crate::checkout_trash::CatchupLaneProbe::Free
    ) {
        crate::warn_unrecorded(
            "remove a gone repository's lane lock",
            fs::remove_file(&lock),
        );
    }
}

/// One pass over the three ledgers in `host_state` at `now_ms`; `volumes` is
/// where volumes mount (`/Volumes`). Returns how many repositories had their
/// records removed.
pub fn prune_pass(host_state: &Path, (now_ms, volumes): (i64, &Path)) -> usize {
    let _span = crate::phase_telemetry::span("storage_ledger_prune");
    let mut names = BTreeSet::new();
    for directory in LEDGER_DIRECTORIES {
        if let Ok(listing) = fs::read_dir(host_state.join(directory)) {
            names.extend(
                listing
                    .filter_map(Result::ok)
                    .map(|entry| entry.file_name())
                    .filter(|name| name.to_string_lossy().ends_with(".json")),
            );
        }
    }
    let mut removed = 0;
    for name in names {
        if removed >= MAX_REMOVALS_PER_PASS {
            break;
        }
        let records: Vec<(PathBuf, Seen)> = LEDGER_DIRECTORIES
            .iter()
            .map(|directory| host_state.join(directory).join(&name))
            .filter_map(|path| inspect(&path).map(|seen| (path, seen)))
            .collect();
        let Some((_, first)) = records.first() else {
            continue;
        };
        let gone = vanished(&first.repository, volumes)
            && records.iter().all(|(_, seen)| {
                seen.repository == first.repository
                    && now_ms.saturating_sub(seen.observed_at_ms) > MIN_RECORD_AGE_MS
                    && (seen.worktree_root.is_empty() || vanished(&seen.worktree_root, volumes))
            });
        if !gone {
            continue;
        }
        for (path, _) in &records {
            crate::warn_unrecorded(
                "remove a gone repository's ledger record",
                fs::remove_file(path),
            );
        }
        remove_lane_lock(host_state, &first.repository);
        crate::phase_telemetry::add("storage_ledger_pruned_repository", Duration::ZERO);
        removed += 1;
    }
    removed
}
