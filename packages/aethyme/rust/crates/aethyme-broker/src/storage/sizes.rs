//! Observed and remembered sizes.

use super::*;

/// Observe one path through the selected sizing policy.
///
/// The recorded path never touches the directory contents. A full storage
/// apply may still request a fresh walk, but the ordinary plan is deliberately
/// assembled from the shared measurement cache so a cheap inventory cannot
/// turn into a recursive scan of every checkout on the host.
pub(super) fn observed_size(
    path: &Path,
    scan: crate::SizeScan,
    records: &mut crate::measurement::SizeRecords,
) -> Option<u64> {
    let key = path.to_string_lossy();
    if scan.measures() {
        let usage = crate::disk_headroom::directory_usage_without_following_links(path).ok()?;
        records.record_usage(&key, usage.bytes, Some(usage.inodes), now_ms());
        Some(usage.bytes)
    } else {
        records.get(&key).map(|record| record.bytes)
    }
}

pub(super) fn observed_inodes(
    path: &Path,
    records: &crate::measurement::SizeRecords,
) -> Option<u64> {
    records
        .get(&path.to_string_lossy())
        .and_then(|record| record.inodes)
}

/// Spend one routine measurement budget on the oldest or never-measured
/// direct storage entry. A failed or timed-out walk records nothing, leaving
/// the corresponding estimate explicitly unknown for the next plan.
pub(super) fn warm_one_storage_size_record(
    main_root: &Path,
    plan: &StoragePlan,
    policy: &crate::RetentionPolicy,
    records: &mut crate::measurement::SizeRecords,
) {
    let paths = storage_size_paths(plan);
    let Some(path) = records.next_to_measure(
        &paths,
        now_ms(),
        i64::from(policy.size_record_ttl_hours).saturating_mul(3_600_000),
    ) else {
        return;
    };
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_millis(policy.routine_size_budget_ms);
    let Some(usage) = crate::disk_headroom::directory_usage_bounded(Path::new(&path), deadline)
    else {
        return;
    };
    records.record_usage(&path, usage.bytes, Some(usage.inodes), now_ms());
    let _ = crate::measurement::save_size_records(main_root, records);
}

fn storage_size_paths(plan: &StoragePlan) -> Vec<String> {
    let mut paths = BTreeSet::new();
    for root in &plan.roots {
        for entry in &root.reconciliation.entries {
            if entry.on_disk {
                paths.insert(entry.path.to_string_lossy().into_owned());
            }
        }
    }
    for checkout in &plan.primary_checkouts {
        for entry in &checkout.git_storage {
            paths.insert(entry.path.to_string_lossy().into_owned());
        }
        for artifact in &checkout.artifacts {
            paths.insert(artifact.path.to_string_lossy().into_owned());
        }
    }
    for entry in &plan.preparation_entries {
        if entry.reclaimable {
            paths.insert(entry.path.to_string_lossy().into_owned());
        }
    }
    paths.into_iter().collect()
}
