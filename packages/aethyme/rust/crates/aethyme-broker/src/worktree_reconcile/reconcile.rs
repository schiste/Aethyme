//! Matching observed directories against the claims on them.

use super::*;

/// Match observed directories against the paths sessions claim.
///
/// `claims` carries every session the broker knows about, closed ones
/// included. A closed session whose worktree still exists is accounted for --
/// the cleanup lane owns that case, and reporting it here as drift would send
/// someone chasing a directory that is already on a policy's list.
pub fn reconcile(
    observed: &[ObservedDirectory],
    claims: &[(i64, String)],
) -> Vec<ReconciledDirectory> {
    observed
        .iter()
        .map(|directory| {
            let claim = claims
                .iter()
                .find(|(_, path)| path == &directory.path)
                .map(|(session_id, _)| DirectoryClaim::Claimed {
                    session_id: *session_id,
                })
                .unwrap_or(DirectoryClaim::Unclaimed);
            ReconciledDirectory {
                path: directory.path.clone(),
                claim,
                git_marker: directory.git_marker,
                estimated_bytes: directory.estimated_bytes,
            }
        })
        .collect()
}

/// Summarise a reconciliation for reporting.
pub fn summarise(
    reconciled: &[ReconciledDirectory],
    scanned_root_count: usize,
) -> WorktreeReconciliation {
    let unclaimed: Vec<&ReconciledDirectory> = reconciled
        .iter()
        .filter(|entry| entry.unclaimed())
        .collect();
    let sized = unclaimed
        .iter()
        .all(|entry| entry.estimated_bytes.is_some());
    WorktreeReconciliation {
        schema_version: WORKTREE_RECONCILIATION_SCHEMA_VERSION,
        complete: true,
        scanned_root_count,
        directory_count: reconciled.len(),
        claimed_count: reconciled.len() - unclaimed.len(),
        unclaimed_count: unclaimed.len(),
        unclaimed_bytes: unclaimed
            .iter()
            .filter_map(|entry| entry.estimated_bytes)
            .fold(0_u64, |total, bytes| total.saturating_add(bytes)),
        sized,
        unclaimed: unclaimed
            .iter()
            .map(|entry| UnclaimedDirectory {
                path: entry.path.clone(),
                kind: entry.kind().to_string(),
                estimated_bytes: entry.estimated_bytes,
            })
            .collect(),
    }
}
