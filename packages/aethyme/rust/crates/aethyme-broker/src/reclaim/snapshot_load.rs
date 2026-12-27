//! Loading a reviewed plan.

use super::*;

/// Load and verify the saved decision set for a confirmation the fresh scan no
/// longer matches. An invalid or tampered snapshot authorizes nothing.
///
/// Verification binds the file to the confirmed digest: the decisions must
/// hash to it under this root. A forged snapshot therefore needs a different
/// digest, which the operator did not confirm. Even an authentic one only
/// narrows: every path it names is re-proved reclaimable by a fresh scan.
/// The scope is hashed too, so the returned scope is the one reviewed.
pub fn load_snapshot(root: &Path, digest: &str) -> io::Result<Option<ReviewedPlan>> {
    let path = snapshot_path(root, digest)?;
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(io::Error::other(format!(
            "reclaim plan snapshot is not a regular file: {}",
            path.display()
        )));
    }
    let bytes = std::fs::read(&path)?;
    let snapshot: ReclaimPlanSnapshot = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if snapshot.schema_version != RECLAIM_PLAN_SCHEMA_VERSION
        || snapshot.root != root
        || snapshot.decisions != decisions_sorted(&snapshot.decisions)
        || decision_digest(root, snapshot.scope.as_deref(), &snapshot.decisions) != snapshot.digest
    {
        return Err(io::Error::other(format!(
            "reclaim plan snapshot is invalid: {}",
            path.display()
        )));
    }
    Ok(Some(ReviewedPlan {
        digest: snapshot.digest,
        scope: snapshot.scope,
        decisions: snapshot.decisions,
    }))
}

fn decisions_sorted(decisions: &[ReclaimDecision]) -> Vec<ReclaimDecision> {
    let mut sorted = decisions.to_vec();
    sorted.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.reclaimable.cmp(&right.reclaimable))
    });
    sorted
}
