//! Grouping the recovery archives.

use super::*;

/// Group every directory under `<host>/recovery-archives/` for reporting.
pub(super) fn inspect_recovery_archives(
    storage_root: &Path,
    scan: crate::SizeScan,
    records: &mut crate::measurement::SizeRecords,
) -> Vec<StorageRecoveryArchiveGroup> {
    #[derive(serde::Deserialize)]
    struct BrokerManifest {
        #[allow(dead_code)]
        session_id: i64,
        #[allow(dead_code)]
        head: String,
        created_at_ms: i64,
    }
    let Some(root) = storage_root
        .parent()
        .map(|base| base.join("recovery-archives"))
    else {
        return Vec::new();
    };
    let Ok(groups) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let is_dir = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    let mut found = Vec::new();
    for group in groups.flatten().map(|entry| entry.path()) {
        if !is_dir(&group) {
            continue;
        }
        let mut entry = StorageRecoveryArchiveGroup {
            path: group.clone(),
            archive_count: 0,
            broker_archive_count: 0,
            estimated_bytes: observed_size(&group, scan, records),
            oldest_created_at_ms: None,
        };
        for archive in std::fs::read_dir(&group)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| is_dir(path))
        {
            entry.archive_count += 1;
            let manifest = std::fs::read(archive.join("manifest.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<BrokerManifest>(&bytes).ok());
            let created = match &manifest {
                Some(manifest) => {
                    entry.broker_archive_count += 1;
                    Some(manifest.created_at_ms)
                }
                None => std::fs::metadata(&archive)
                    .and_then(|meta| meta.modified())
                    .ok()
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|since| since.as_millis() as i64),
            };
            if let Some(created) = created {
                entry.oldest_created_at_ms = Some(
                    entry
                        .oldest_created_at_ms
                        .map_or(created, |oldest| oldest.min(created)),
                );
            }
        }
        found.push(entry);
    }
    found.sort_by(|left, right| left.path.cmp(&right.path));
    found
}
