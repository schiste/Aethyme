//! Repository modes and writing their schema markers.

use super::*;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryMode {
    Canonical,
    LocalOnly,
}

impl RepositoryMode {
    pub(super) fn marker_path(self) -> &'static str {
        match self {
            Self::Canonical => CANONICAL_MARKER_PATH,
            Self::LocalOnly => LOCAL_MARKER_PATH,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepositoryMarker {
    pub schema_version: u32,
    pub applied_migrations: Vec<String>,
}

pub fn write_current_marker(repo: &Path, mode: RepositoryMode) -> Result<(), String> {
    write_marker(
        repo,
        mode,
        &RepositoryMarker {
            schema_version: REPOSITORY_SCHEMA_VERSION,
            applied_migrations: vec![MIGRATION_ID.into()],
        },
    )
}

pub(super) fn write_pending_marker(repo: &Path, mode: RepositoryMode) -> Result<(), String> {
    write_marker(
        repo,
        mode,
        &RepositoryMarker {
            schema_version: 0,
            applied_migrations: vec![MIGRATION_IN_PROGRESS.into()],
        },
    )
}

fn write_marker(
    repo: &Path,
    mode: RepositoryMode,
    marker: &RepositoryMarker,
) -> Result<(), String> {
    let mut bytes = serde_json::to_vec_pretty(&marker).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    atomic_write(&repo.join(mode.marker_path()), &bytes)
}
