//! Listing records and removing the stale ones.

use super::*;

/// Record files with their modification time, at most [`MAX_SCANNED_ENTRIES`].
pub(super) fn record_files(directory: &Path) -> Vec<(PathBuf, SystemTime, bool)> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .take(MAX_SCANNED_ENTRIES)
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let temporary = name.starts_with('.') && name.ends_with(".tmp");
            if !temporary && (name.starts_with('.') || !name.ends_with(".json")) {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            if !metadata.is_file() {
                return None;
            }
            Some((entry.path(), metadata.modified().ok()?, temporary))
        })
        .collect()
}

fn older_than_stale(modified: SystemTime, now: SystemTime) -> bool {
    now.duration_since(modified)
        .is_ok_and(|age| age.as_millis() > STALE_AFTER_MS as u128)
}

/// Remove records (and partial writes) nobody has rewritten for longer than
/// the stale threshold: what a killed or timed-out prepare left behind.
pub(super) fn sweep_stale(directory: &Path, now: SystemTime) {
    for (path, modified, _) in record_files(directory) {
        if older_than_stale(modified, now)
            && let Err(error) = std::fs::remove_file(&path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            crate::warn_unrecorded(
                "remove a stale preparation-cache activity record",
                Err::<(), _>(error),
            );
        }
    }
}

/// Fresh records, optionally for one repository and one session, newest
/// first. Read-only and bounded: freshness is judged before any cap, so stale
/// records can never hide a live one; it never creates state.
pub(crate) fn read_current(
    resource_db_path: &Path,
    repository: Option<&str>,
    session_id: Option<i64>,
    now_ms: i64,
) -> Vec<PreparationCacheActivity> {
    let Some(directory) = state_directory(resource_db_path) else {
        return Vec::new();
    };
    let now = SystemTime::now();
    let mut files: Vec<_> = record_files(&directory)
        .into_iter()
        .filter(|(_, modified, temporary)| !temporary && !older_than_stale(*modified, now))
        .collect();
    files.sort_by_key(|(_, modified, _)| std::cmp::Reverse(*modified));
    let mut records: Vec<_> = files
        .into_iter()
        .take(MAX_RECORDS)
        .filter_map(|(path, _, _)| read_record(&path).ok())
        .filter(|record| {
            repository.is_none_or(|repository| record.repository == repository)
                && session_id.is_none_or(|session| record.session_id == session)
                && now_ms.saturating_sub(record.updated_at_ms) <= STALE_AFTER_MS
        })
        .collect();
    records.sort_by_key(|record| std::cmp::Reverse(record.updated_at_ms));
    records
}
