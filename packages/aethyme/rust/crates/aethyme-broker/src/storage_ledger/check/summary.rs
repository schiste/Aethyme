//! The saved summary of what a pass found.

use super::*;

/// What a command reads at start.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub updated_at_ms: u64,
    pub roots: Vec<Root>,
    pub over_budget: Vec<(String, u64, u64)>,
    pub unclassified_bytes: u64,
    pub unclassified_entries: u64,
    pub floor_bytes: u64,
    #[serde(default)]
    pub hard_minimum_bytes: u64,
    /// Removals the last pass found eligible, for a command short of space;
    /// each is re-checked before removal.
    pub reclaimable: Vec<Reclaimable>,
    pub unlanded_archives: Vec<String>,
    /// Archives kept at their retention age because they hold unlanded
    /// work, named with their session and restore command in advice.
    #[serde(default)]
    pub unlanded_archives_at_age: Vec<String>,
    pub last_kick_ms: u64,
    /// Archives that expire within the notice week, soonest first (the
    /// first 20), and how many there are.
    #[serde(default)]
    pub archives_expiring: Vec<ExpiringArchive>,
    #[serde(default)]
    pub archives_expiring_total: u64,
    /// Worker starts skipped because no installed binary of this build was
    /// found (only a temporary copy runs).
    #[serde(default)]
    pub worker_spawns_skipped: u64,
}

/// One archive about to expire, as advice shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpiringArchive {
    /// `<pool>/<archive>`, as `storage keep-archive` takes it.
    pub id: String,
    /// The repository pool (the archive's parent directory name).
    pub pool: String,
    pub session_id: Option<i64>,
    pub bytes: u64,
    pub expires_ms: u64,
    /// When this expiry was first announced; removal waits a week from it.
    pub noticed_at_ms: u64,
}

/// One removal a command may perform at once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reclaimable {
    pub class: Class,
    pub root_kind: RootKind,
    pub root: PathBuf,
    pub relative: String,
    pub bytes: u64,
    pub newest_ms: u64,
}

impl Summary {
    pub fn load(host_state: &Path) -> Self {
        fs::read(host_state.join(SUMMARY_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, host_state: &Path) -> io::Result<()> {
        write_atomically(
            &host_state.join(SUMMARY_FILE),
            &serde_json::to_vec(self).map_err(io::Error::other)?,
        )
    }
}
