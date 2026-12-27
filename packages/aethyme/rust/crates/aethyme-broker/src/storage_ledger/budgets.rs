//! The configured budgets and how they are loaded.

use super::*;

/// The budgets, from defaults and `<host state>/storage.toml` `[budget]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Budgets {
    pub recovery_archives_bytes: u64,
    /// Per repository: each repository's gate caches are judged on their own.
    pub gate_cache_bytes_per_repository: u64,
    pub symbol_index_bytes: u64,
    pub graph_stores_bytes: u64,
    pub main_graphs_bytes: u64,
    pub qualification_retained_bytes: u64,
    pub tool_caches_bytes: u64,
    pub preparation_cache_bytes: u64,
    pub host_state_total_bytes: u64,
    pub host_cache_total_bytes: u64,
    pub storage_total_bytes: u64,
    /// Below this free space on a volume, eviction runs unpaced and advice
    /// warns (recovery archives excepted: see
    /// `recovery_archive_free_floor_percent`).
    pub free_floor_bytes: u64,
    /// The recovery archive floor of a volume is the larger of
    /// `free_floor_bytes` and this share (percent) of the volume's size,
    /// capped at `recovery_archive_free_floor_cap_bytes`. While the
    /// volume's free space is below it, the oldest recovery archives on it
    /// that may go (landed, past their promised retention, not kept) are
    /// removed, paced and within a time budget, until free space is back at
    /// the floor. `0` leaves `free_floor_bytes` alone.
    pub recovery_archive_free_floor_percent: u64,
    /// The most the share may add: with the defaults a 1 TB disk (931 GiB)
    /// gets a 20 GiB floor, not 93 GiB. `0` leaves `free_floor_bytes` alone.
    pub recovery_archive_free_floor_cap_bytes: u64,
    /// Below this, commands that write to that volume refuse once a bounded
    /// reclaim did not free enough.
    pub hard_minimum_bytes: u64,
    /// Recovery archives, landed or not, expire this many days after their
    /// manifest's creation (never sooner than their own minimum retention,
    /// nor than a week after the ledger first saw them); 0 turns it off.
    pub unlanded_archive_days: u64,
    /// Whether an archive holding unlanded commits or uncommitted changes
    /// may expire by age at all. Off by default: at its age such an archive
    /// is kept and named in advice (with its session and restore command)
    /// until its owner dismisses it (`storage keep-archive <id> --dismiss`)
    /// or this is turned on. Fully landed archives expire either way.
    pub expire_unlanded_archives: bool,
    /// `broker status` advises (`storage.host-temp-large`) when a host temp
    /// folder (the per-user temp folder, `/tmp`) holds at least this much.
    /// Those entries are reported, never deleted: they are not Aethyme's.
    pub host_temp_advice_bytes: u64,
    /// ... or at least this many top-level entries.
    pub host_temp_advice_entries: u64,
    /// ... or a sizeable one sits on a volume with less free space than this.
    pub host_temp_free_floor_bytes: u64,
    /// The host-wide artifact max age, in hours (`0` turns it off): build
    /// output and caches Aethyme can prove rebuildable and unused are
    /// removed once unused this long, whatever the budgets
    /// ([`artifact_age`]): gate cache entries and superseded local build
    /// units, Cargo targets in session scratch directories and in the main
    /// checkouts of registered repositories, empty leftover worktree roots,
    /// and (by the idle strip) the Cargo targets of sessions idle this long.
    pub artifact_max_age_hours: u64,
    /// Each repository's own `gate_cache_bytes_budget`, as its broker last
    /// registered it; it wins over the host default.
    #[serde(skip)]
    pub gate_cache_by_repository: BTreeMap<String, u64>,
}

impl Default for Budgets {
    fn default() -> Self {
        Self {
            recovery_archives_bytes: 4 * GIB,
            gate_cache_bytes_per_repository: 4 * GIB,
            symbol_index_bytes: 2 * GIB,
            graph_stores_bytes: 2 * GIB,
            main_graphs_bytes: 256 * MIB,
            qualification_retained_bytes: GIB,
            tool_caches_bytes: 8 * GIB,
            preparation_cache_bytes: 4 * GIB,
            host_state_total_bytes: 16 * GIB,
            host_cache_total_bytes: 12 * GIB,
            storage_total_bytes: 48 * GIB,
            free_floor_bytes: 10 * GIB,
            recovery_archive_free_floor_percent: 10,
            recovery_archive_free_floor_cap_bytes: 20 * GIB,
            hard_minimum_bytes: 2 * GIB,
            // Archive-then-delete keeps idle work only in its archive, so
            // archives are kept a quarter (was 30 days).
            unlanded_archive_days: 90,
            expire_unlanded_archives: false,
            host_temp_advice_bytes: 8 * GIB,
            host_temp_advice_entries: 5_000,
            host_temp_free_floor_bytes: 10 * GIB,
            artifact_max_age_hours: DEFAULT_ARTIFACT_MAX_AGE_HOURS,
            gate_cache_by_repository: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct BudgetFile {
    #[serde(default)]
    pub(super) budget: Budgets,
    /// Read by [`placement::Placement::load`].
    #[serde(default)]
    #[allow(dead_code)]
    pub(super) placement: Option<toml::Value>,
}

impl Budgets {
    /// Defaults overridden by `<host state>/storage.toml`; an unreadable or
    /// invalid file keeps the defaults and says why.
    pub fn load(host_state: &Path) -> (Self, Option<String>) {
        let (mut budgets, error) = match fs::read_to_string(host_state.join(BUDGET_FILE)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => (Self::default(), None),
            Err(error) => (Self::default(), Some(format!("{BUDGET_FILE}: {error}"))),
            Ok(text) => match toml::from_str::<BudgetFile>(&text) {
                Ok(file) => (file.budget, None),
                Err(error) => (Self::default(), Some(format!("{BUDGET_FILE}: {error}"))),
            },
        };
        budgets.gate_cache_by_repository = fs::read(host_state.join(check::GATE_BUDGETS_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        (budgets, error)
    }

    /// The artifact max age, `None` when `artifact_max_age_hours` is 0.
    pub fn artifact_max_age(&self) -> Option<Duration> {
        (self.artifact_max_age_hours > 0)
            .then(|| Duration::from_secs(self.artifact_max_age_hours.saturating_mul(60 * 60)))
    }

    /// A repository's gate cache budget: its configured one, else the
    /// host default.
    pub fn gate_budget(&self, repository: &str) -> u64 {
        self.gate_cache_by_repository
            .get(repository)
            .copied()
            .unwrap_or(self.gate_cache_bytes_per_repository)
    }
}
