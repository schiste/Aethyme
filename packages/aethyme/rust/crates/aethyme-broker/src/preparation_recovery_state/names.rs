//! Names and places of recovery records.

use super::*;

pub(super) fn record_name(cache_root: &Path, repository: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(cache_root.as_os_str().as_encoded_bytes());
    hasher.update([0]);
    hasher.update(repository.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{hex}.json")
}

pub(super) fn state_directory(resource_db_path: &Path) -> Option<PathBuf> {
    resource_db_path
        .parent()
        .map(|parent| parent.join(DIRECTORY))
}
