//! Writing and reading recovery records.

use super::*;

pub(super) fn write_record(path: &Path, record: &RotationRecoveryRecord) -> std::io::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| std::io::Error::other("recovery record has no directory"))?;
    std::fs::create_dir_all(directory)?;
    let bytes = serde_json::to_vec_pretty(record).map_err(std::io::Error::other)?;
    let temporary = directory.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("record"),
        std::process::id()
    ));
    let written = (|| {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    if written.is_err() {
        crate::warn_unrecorded(
            "remove a partial preparation-cache recovery record",
            std::fs::remove_file(&temporary),
        );
    }
    written
}

pub(super) fn read_record(path: &Path) -> std::io::Result<RotationRecoveryRecord> {
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.len() > MAX_RECORD_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "recovery record is not a bounded regular file",
        ));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)?;
    let record: RotationRecoveryRecord = serde_json::from_slice(&bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    if record.schema != SCHEMA {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "recovery record has an unknown schema",
        ));
    }
    Ok(record)
}

/// Read every recorded recovery for this host, read-only and bounded.
///
/// Opens only the record directory and its small files: it never creates
/// state and never walks a cache store. Records that are missing, oversized
/// or malformed are skipped. An in-progress record that stopped updating is
/// reported as stalled, and completed recoveries older than a day are
/// omitted.
pub(crate) fn read_records(resource_db_path: &Path, now_ms: i64) -> Vec<RotationRecoveryRecord> {
    let Some(directory) = state_directory(resource_db_path) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&directory) else {
        return Vec::new();
    };
    let mut names: Vec<_> = entries
        .take(MAX_SCANNED_ENTRIES)
        .filter_map(Result::ok)
        .map(|entry| entry.file_name())
        .filter(|name| {
            name.to_str()
                .is_some_and(|name| !name.starts_with('.') && name.ends_with(".json"))
        })
        .collect();
    names.sort();
    let mut records: Vec<_> = names
        .into_iter()
        .take(MAX_RECORDS)
        .filter_map(|name| read_record(&directory.join(name)).ok())
        .filter_map(|mut record| {
            let age = now_ms.saturating_sub(record.updated_at_ms);
            match record.state {
                RotationRecoveryState::Complete if age > COMPLETE_VISIBLE_FOR_MS => None,
                RotationRecoveryState::InProgress if age > IN_PROGRESS_STALE_AFTER_MS => {
                    record.state = RotationRecoveryState::Stalled;
                    Some(record)
                }
                _ => Some(record),
            }
        })
        .collect();
    records.sort_by(|left, right| {
        left.cache_root
            .cmp(&right.cache_root)
            .then_with(|| left.repository.cmp(&right.repository))
    });
    records
}

/// One human line per record, for `doctor`.
pub(crate) fn describe(record: &RotationRecoveryRecord) -> String {
    let state = match record.state {
        RotationRecoveryState::InProgress => "in progress",
        RotationRecoveryState::Stalled => "stalled",
        RotationRecoveryState::Complete => "complete",
    };
    let remaining = match (record.state, record.remaining_entries) {
        (RotationRecoveryState::Complete, _) => String::new(),
        (_, Some(entries)) if record.remaining_entries_is_lower_bound => {
            format!(", at least {entries} remaining")
        }
        (_, Some(entries)) => format!(", {entries} remaining"),
        (_, None) => ", remaining not counted".into(),
    };
    format!(
        "{state}: repository {} generation {}: {} entries unlinked over {} attempt(s){remaining}",
        &record.repository[..record.repository.len().min(12)],
        record.retired_generation.as_deref().unwrap_or("unknown"),
        record.entries_unlinked_total,
        record.attempts,
    )
}
