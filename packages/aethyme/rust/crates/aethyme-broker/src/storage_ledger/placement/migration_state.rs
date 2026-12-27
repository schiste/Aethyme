//! The saved state of the migration.

use super::*;

/// The migration's persisted progress.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationState {
    /// The last archive id (`<key>/<archive>`) a pass reached: the next one
    /// starts after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default)]
    pub archives_migrated_total: u64,
    #[serde(default)]
    pub bytes_migrated_total: u64,
    #[serde(default)]
    pub archives_failed_total: u64,
}

impl MigrationState {
    pub fn load(host_state: &Path) -> Self {
        fs::read(host_state.join(MIGRATION_STATE_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub(super) fn save(&self, host_state: &Path) -> io::Result<()> {
        write_atomically(
            &host_state.join(MIGRATION_STATE_FILE),
            &serde_json::to_vec(self).map_err(io::Error::other)?,
        )
    }
}
