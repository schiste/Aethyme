//! Reading and classifying schema markers.

use super::*;

pub(super) fn read_marker(
    repo: &Path,
    mode: RepositoryMode,
) -> Result<Option<RepositoryMarker>, String> {
    if let Some(blocker) = managed_path_blocker(repo, mode.marker_path())? {
        return Err(blocker);
    }
    let path = repo.join(mode.marker_path());
    if !path.exists() {
        return Ok(None);
    }
    let metadata = std::fs::symlink_metadata(&path)
        .map_err(|error| format!("{}: {error}", mode.marker_path()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!("{} must be a regular file", mode.marker_path()));
    }
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    serde_json::from_slice(&bytes).map(Some).map_err(|error| {
        format!(
            "{} is not a valid repository marker: {error}",
            mode.marker_path()
        )
    })
}

pub(super) fn classify_marker(marker: Option<&RepositoryMarker>) -> RepositoryCompatibility {
    match marker {
        Some(marker) if marker_is_current(marker) => RepositoryCompatibility::Current,
        Some(marker) if marker.schema_version > REPOSITORY_SCHEMA_VERSION => {
            RepositoryCompatibility::NewerThanBinary
        }
        Some(marker) if marker_upgrade_is_in_progress(marker) => {
            RepositoryCompatibility::UpgradeInProgress
        }
        Some(_) | None => RepositoryCompatibility::UpgradeRequired,
    }
}

pub(super) fn marker_is_current(marker: &RepositoryMarker) -> bool {
    marker.schema_version == REPOSITORY_SCHEMA_VERSION
        && marker
            .applied_migrations
            .iter()
            .any(|migration| migration == MIGRATION_ID)
}

pub(super) fn marker_upgrade_is_in_progress(marker: &RepositoryMarker) -> bool {
    marker
        .applied_migrations
        .iter()
        .any(|migration| migration == MIGRATION_IN_PROGRESS)
}
