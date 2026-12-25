//! Inspecting primary checkouts and their idle artifacts.

use super::*;

pub(super) fn inspect_primary_checkouts(
    invoking_main_root: &Path,
    roots: &[StorageRoot],
    scan: crate::SizeScan,
    records: &mut crate::measurement::SizeRecords,
) -> (Vec<StoragePrimaryCheckout>, Vec<StoragePrimaryCandidate>) {
    let mut paths = BTreeSet::new();
    if is_enrolled_primary_checkout(invoking_main_root) {
        paths.insert(normalise(invoking_main_root));
    }
    for root in roots {
        if root.marker_status == StorageMarkerStatus::Valid
            && root.owner_exists == Some(true)
            && root
                .repository_root
                .as_deref()
                .is_some_and(is_enrolled_primary_checkout)
        {
            paths.insert(normalise(root.repository_root.as_deref().unwrap()));
        }
    }

    let mut checkouts = paths
        .into_iter()
        .map(|path| inspect_primary_checkout(&path, scan, records))
        .collect::<Vec<_>>();
    checkouts.sort_by(|left, right| left.path.cmp(&right.path));
    // Reporting spans every enrolled checkout on the host; deleting does not.
    // `storage apply` is confirmed by one digest produced from wherever the
    // operator happened to run `plan`, and nothing in that confirmation names
    // another repository. A sibling checkout therefore stays visible in the
    // inventory -- which is what makes the disk legible -- while only the
    // invoking checkout can lose bytes to it.
    let invoking = normalise(invoking_main_root);
    let mut candidates = checkouts
        .iter()
        .filter(|checkout| normalise(&checkout.path) == invoking)
        .flat_map(|checkout| {
            checkout
                .artifacts
                .iter()
                .filter(|artifact| artifact.reclaimable)
                .map(|artifact| StoragePrimaryCandidate {
                    path: artifact.path.clone(),
                    checkout_path: checkout.path.clone(),
                    repository_key: checkout.repository_key.clone(),
                    name: artifact.name.clone(),
                    estimated_bytes: artifact.estimated_bytes,
                    estimated_inodes: artifact.estimated_inodes,
                    reason: artifact.reason.clone(),
                })
        })
        .collect::<Vec<_>>();
    candidates.sort_by(|left, right| left.path.cmp(&right.path));
    (checkouts, candidates)
}

/// How long an artifact directory must have been still before the primary
/// lane will consider deleting it.
///
/// Long enough to span a link step or a slow test binary, short enough that a
/// checkout nobody is working in becomes reclaimable within one coffee break.
pub(super) const PRIMARY_ARTIFACT_IDLE_MS: u64 = 30 * 60 * 1_000;

/// Whether `dir` or any of its immediate entries changed inside `window_ms`.
///
/// Only the top level is read. A deep walk of a multi-gigabyte `target/` is
/// precisely the cost this lane exists to reclaim, and a live build touches the
/// top level often enough -- profile directories, lock files, fingerprint
/// stamps -- for one level to answer the question being asked.
///
/// Every unreadable case answers "recently modified". The caller uses this to
/// decide whether deleting is safe, so not knowing must never read as safe.
pub(super) fn directory_modified_within(dir: &Path, window_ms: u64) -> bool {
    let cutoff = match SystemTime::now().checked_sub(Duration::from_millis(window_ms)) {
        Some(cutoff) => cutoff,
        None => return true,
    };
    let recent = |metadata: &std::fs::Metadata| {
        metadata
            .modified()
            .map(|modified| modified > cutoff)
            .unwrap_or(true)
    };
    if std::fs::symlink_metadata(dir)
        .as_ref()
        .map(recent)
        .unwrap_or(true)
    {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return true;
    };
    entries
        .flatten()
        .any(|entry| entry.metadata().as_ref().map(recent).unwrap_or(true))
}
