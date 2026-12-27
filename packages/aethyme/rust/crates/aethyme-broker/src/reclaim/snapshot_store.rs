//! Saving the snapshot of a reviewed plan.

use super::*;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct ReclaimPlanSnapshot {
    pub(super) schema_version: u8,
    pub(super) digest: String,
    pub(super) root: PathBuf,
    /// The one worktree a session-scoped review covered; absent for the
    /// whole root, which is how every earlier snapshot reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) scope: Option<PathBuf>,
    pub(super) decisions: Vec<ReclaimDecision>,
}

/// A saved review, verified against the digest an operator confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewedPlan {
    pub digest: String,
    /// The one worktree the review covered, or `None` for the whole root.
    pub scope: Option<PathBuf>,
    pub decisions: Vec<ReclaimDecision>,
}

pub(super) fn snapshot_path(root: &Path, digest: &str) -> io::Result<PathBuf> {
    if !is_reclaim_plan_digest(digest) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "reclaim plan digest must be a 64-character hexadecimal SHA-256",
        ));
    }
    Ok(root.join(format!(
        "{RECLAIM_PLAN_FILENAME_PREFIX}{digest}{RECLAIM_PLAN_FILENAME_SUFFIX}"
    )))
}

/// Whether a reclaim confirmation has the exact digest syntax used by plan
/// snapshots. Keep this pure so CLI refusals can happen before opening broker
/// state or scanning a worktree root.
pub(crate) fn is_reclaim_plan_digest(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn ensure_regular_snapshot(path: &Path) -> io::Result<()> {
    let metadata = std::fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(io::Error::other(format!(
            "reclaim plan snapshot is not a regular file: {}",
            path.display()
        )));
    }
    Ok(())
}

/// Save a reviewed decision set beside the host-scoped worktree root.
///
/// The digest is part of the filename so concurrent operators do not overwrite
/// one another's review evidence. An apply whose fresh scan no longer hashes to
/// the confirmed digest loads this snapshot to learn which paths were reviewed
/// reclaimable (see [`restrict_to_review`]).
pub fn save_snapshot(
    root: &Path,
    scope: Option<&Path>,
    digest: &str,
    candidates: &[ReclaimCandidate],
) -> io::Result<()> {
    std::fs::create_dir_all(root)?;
    let decisions = decisions(candidates);
    if decision_digest(root, scope, &decisions) != digest {
        return Err(io::Error::other(
            "reclaim plan snapshot digest does not match its decision set",
        ));
    }
    let path = snapshot_path(root, digest)?;
    match std::fs::symlink_metadata(&path) {
        Ok(_) => ensure_regular_snapshot(&path)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let snapshot = ReclaimPlanSnapshot {
        schema_version: RECLAIM_PLAN_SCHEMA_VERSION,
        digest: digest.to_string(),
        root: root.to_path_buf(),
        scope: scope.map(Path::to_path_buf),
        decisions,
    };
    let bytes = serde_json::to_vec_pretty(&snapshot).map_err(io::Error::other)?;
    write_bookkeeping(&path, &bytes, |temporary| std::fs::rename(temporary, &path))?;
    // Every plan leaves one review snapshot and nothing ever removed them:
    // 1,214 had piled up at the busiest repository's pool root. The writer
    // sweeps the old ones it can prove stale (bounded), keeping this one.
    let pruned = prune_review_snapshots(
        root,
        std::time::SystemTime::now(),
        Instant::now() + SNAPSHOT_PRUNE_BUDGET,
        SNAPSHOT_PRUNE_MAX,
        Some(&path),
    );
    if pruned > 0 {
        crate::phase_telemetry::add("reclaim_snapshots_pruned", Duration::ZERO);
    }
    Ok(())
}
