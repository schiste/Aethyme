//! The ledger itself: reading, writing and totalling it.

use super::*;

/// The persisted ledger.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ledger {
    pub schema: u32,
    pub updated_at_ms: u64,
    pub roots: Vec<Root>,
    pub items: Vec<Item>,
    pub volumes: Vec<Volume>,
    pub telemetry: BTreeMap<Class, ClassTelemetry>,
    /// Recovery archives announced as expiring (`<pool>/<id>`): when first
    /// published, in how many passes, and when last.
    #[serde(default)]
    pub archive_notices: BTreeMap<String, Notice>,
    /// Set for one pass when the clock went back or passes stopped for over
    /// a week: nothing is removed by age in that pass.
    #[serde(skip)]
    pub age_frozen: bool,
    #[serde(default)]
    pub archive_telemetry: ArchiveTelemetry,
    /// Round-robin position of the next entry to measure.
    pub cursor: usize,
    pub last_pass: Option<PassReport>,
}

impl Ledger {
    pub fn load(host_state: &Path) -> Self {
        fs::read(host_state.join(LEDGER_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .filter(|ledger| ledger.schema == LEDGER_SCHEMA)
            .unwrap_or_else(|| Self {
                schema: LEDGER_SCHEMA,
                ..Self::default()
            })
    }

    pub fn save(&self, host_state: &Path) -> io::Result<()> {
        write_atomically(
            &host_state.join(LEDGER_FILE),
            &serde_json::to_vec(self).map_err(io::Error::other)?,
        )
    }

    /// Measured bytes per class.
    pub fn class_bytes(&self) -> BTreeMap<Class, u64> {
        let mut totals = BTreeMap::new();
        for item in self.items.iter().filter(|item| item.measured) {
            *totals.entry(item.class).or_insert(0) += item.bytes;
        }
        totals
    }

    /// Measured bytes per root (worktrees are never measured here).
    pub fn root_bytes(&self) -> BTreeMap<RootKind, u64> {
        let mut totals = BTreeMap::new();
        for item in self.items.iter().filter(|item| item.measured) {
            *totals.entry(item.root_kind).or_insert(0) += item.bytes;
        }
        totals
    }
}
