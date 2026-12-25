//! Which cache entries are retained and which may go.

use super::*;

pub(super) fn inspect_preparation_cache_with_liveness(
    cache_root: &Path,
    liveness: &PreparationCacheLiveness,
    scan: crate::SizeScan,
    records: &mut crate::measurement::SizeRecords,
) -> (
    Vec<StoragePreparationEntry>,
    Vec<StoragePreparationCandidate>,
) {
    let liveness_unknown = matches!(liveness, PreparationCacheLiveness::Unknown);

    let mut entries = Vec::new();
    let Ok(repositories) = std::fs::read_dir(cache_root) else {
        return (entries, Vec::new());
    };
    for repository in repositories.flatten() {
        let repository_path = repository.path();
        if !is_real_directory(&repository_path) {
            continue;
        }
        let repository_name = repository.file_name().to_string_lossy().into_owned();
        let Some((_, retired)) = preparation_cache_repository_identity(&repository_name) else {
            entries.push(retained_preparation_entry(
                repository_path,
                repository_name,
                String::new(),
                "repository directory name is not a managed preparation-cache identity; retained",
            ));
            continue;
        };
        if retired {
            if liveness_unknown {
                entries.push(retained_preparation_entry(
                    repository_path,
                    repository_name,
                    String::new(),
                    "checkout preparation liveness could not be verified; retaining cache entries",
                ));
                continue;
            }
            let managed_layout = retired_preparation_store_layout(&repository_path, None);
            let estimated_bytes = managed_layout
                .then(|| observed_size(&repository_path, scan, records))
                .flatten();
            let estimated_inodes = managed_layout
                .then(|| observed_inodes(&repository_path, records))
                .flatten();
            entries.push(StoragePreparationEntry {
                path: repository_path,
                repository: repository_name,
                key: String::new(),
                estimated_bytes,
                estimated_inodes,
                reclaimable: managed_layout,
                reason: if managed_layout {
                    "retired preparation-cache store from a completed budget rotation".into()
                } else {
                    "retired preparation-cache store has an unknown layout; retained".into()
                },
            });
            continue;
        }
        let Ok(keys) = std::fs::read_dir(&repository_path) else {
            entries.push(retained_preparation_entry(
                repository_path,
                repository_name,
                String::new(),
                "preparation-cache keys could not be inspected; retained",
            ));
            continue;
        };
        for key_entry in keys.flatten() {
            let path = key_entry.path();
            let key = key_entry.file_name().to_string_lossy().into_owned();
            if is_real_directory(&path) && is_shared_package_store(&key) {
                entries.push(retained_preparation_entry(
                    path,
                    repository_name.clone(),
                    key,
                    "repository-wide package store shared by every input set; removed only by a whole-store rotation",
                ));
                continue;
            }
            if !is_real_directory(&path) || !is_preparation_cache_key(&key) {
                entries.push(retained_preparation_entry(
                    path,
                    repository_name.clone(),
                    key,
                    "preparation-cache key path does not match the managed layout; retained",
                ));
                continue;
            }
            let live = match liveness {
                PreparationCacheLiveness::Known(live_keys) => live_keys.contains(&key),
                PreparationCacheLiveness::Unknown => true,
            };
            // Measuring is the expensive half, so a live entry is counted but
            // never walked: its size cannot change the decision.
            let estimated_bytes = if !live {
                observed_size(&path, scan, records)
            } else {
                None
            };
            let estimated_inodes = if !live {
                observed_inodes(&path, records)
            } else {
                None
            };
            let reason = if liveness_unknown {
                "checkout preparation liveness could not be verified; retaining cache entries"
                    .into()
            } else if live {
                "a checkout on this host still computes this key".into()
            } else {
                "no checkout on this host computes this key; its inputs have changed".into()
            };
            entries.push(StoragePreparationEntry {
                path,
                repository: repository_name.clone(),
                key,
                estimated_bytes,
                estimated_inodes,
                reclaimable: !live,
                reason,
            });
        }
    }
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    let candidates = entries
        .iter()
        .filter(|entry| entry.reclaimable)
        .map(|entry| StoragePreparationCandidate {
            path: entry.path.clone(),
            repository: entry.repository.clone(),
            key: entry.key.clone(),
            estimated_bytes: entry.estimated_bytes,
            estimated_inodes: entry.estimated_inodes,
            reason: entry.reason.clone(),
        })
        .collect::<Vec<_>>();
    (entries, candidates)
}

fn retained_preparation_entry(
    path: PathBuf,
    repository: String,
    key: String,
    reason: &str,
) -> StoragePreparationEntry {
    StoragePreparationEntry {
        path,
        repository,
        key,
        estimated_bytes: None,
        estimated_inodes: None,
        reclaimable: false,
        reason: reason.into(),
    }
}
