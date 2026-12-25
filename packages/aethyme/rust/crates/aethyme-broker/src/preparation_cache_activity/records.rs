//! Writing and reading the record of who is using the cache.

use super::*;

pub(super) fn state_directory(resource_db_path: &Path) -> Option<PathBuf> {
    resource_db_path
        .parent()
        .map(|parent| parent.join(DIRECTORY))
}

/// One record per repository and session, so a rerun after a killed prepare
/// overwrites the record it left instead of adding another.
pub(super) fn record_name(repository: &str, session_id: i64) -> String {
    let repository: String = repository
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(16)
        .collect();
    format!("{repository}-{session_id}.json")
}

pub(super) fn write_record(path: &Path, record: &PreparationCacheActivity) -> std::io::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| std::io::Error::other("activity record has no directory"))?;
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
        std::fs::rename(&temporary, path)
    })();
    if written.is_err() {
        crate::warn_unrecorded(
            "remove a partial preparation-cache activity record",
            std::fs::remove_file(&temporary),
        );
    }
    written
}

pub(super) fn read_record(path: &Path) -> std::io::Result<PreparationCacheActivity> {
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.len() > MAX_RECORD_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "activity record is not a bounded regular file",
        ));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)?;
    let record: PreparationCacheActivity = serde_json::from_slice(&bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    if record.schema != SCHEMA {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "activity record has an unknown schema",
        ));
    }
    Ok(record)
}
