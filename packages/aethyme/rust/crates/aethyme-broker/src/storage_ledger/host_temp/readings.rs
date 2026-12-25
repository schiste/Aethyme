//! The recorded reading of the temporary roots.

use super::*;

/// Which host temp folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TempKind {
    /// The per-user temp folder (`getconf DARWIN_USER_TEMP_DIR` on macOS).
    UserTemp,
    /// `/tmp`.
    SystemTmp,
}

impl TempKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::UserTemp => "the per-user temp folder",
            Self::SystemTmp => "/tmp",
        }
    }
}

/// One folder to measure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TempRoot {
    pub kind: TempKind,
    pub path: PathBuf,
}

/// One folder's reading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootReading {
    pub kind: TempKind,
    pub path: PathBuf,
    /// Top-level entries (at most [`ENTRY_LIMIT`]; `entries_capped` beyond).
    pub entries: u64,
    pub entries_capped: bool,
    /// Top-level entries owned by another user: counted, never walked nor
    /// sized.
    #[serde(default)]
    pub other_users_entries: u64,
    /// The broker's own command-temp alias directory (`ae<uid>`), left out
    /// of these totals: it is Aethyme's.
    #[serde(default)]
    pub aethyme_entries_excluded: u64,
    /// Allocated bytes of the measured entries: a lower bound when
    /// `partial`.
    pub bytes: u64,
    /// Entries with no size yet (the deadline came first).
    pub unmeasured_entries: u64,
    /// Some entry is unmeasured or measured only up to the deadline, or the
    /// listing was capped.
    pub partial: bool,
    pub free_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    /// Entries walked by this reading, and the time it took.
    pub walked_entries: u64,
    pub measure_ms: u64,
}

/// One trend point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sample {
    pub at_ms: u64,
    pub kind: TempKind,
    pub bytes: u64,
    pub entries: u64,
}

/// The persisted reading.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub updated_at_ms: u64,
    pub roots: Vec<RootReading>,
    /// Hourly samples per root, oldest first.
    #[serde(default)]
    pub history: Vec<Sample>,
}

impl Reading {
    /// The last reading, or an empty one. Reads one small file.
    pub fn load(host_state: &Path) -> Self {
        fs::read(host_state.join(HOST_TEMP_DIRECTORY).join(READING_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Bytes `kind` grew by since the oldest sample within the last day,
    /// and the hours between: the trend an owner reads.
    pub fn growth(&self, kind: TempKind, now: u64) -> Option<(i64, u64)> {
        let day_ago = now.saturating_sub(24 * duration_ms(HOUR));
        let first = self
            .history
            .iter()
            .find(|sample| sample.kind == kind && sample.at_ms >= day_ago)?;
        let current = self.roots.iter().find(|root| root.kind == kind)?;
        let hours = now.saturating_sub(first.at_ms) / duration_ms(HOUR);
        (hours > 0).then(|| {
            (
                i64::try_from(current.bytes).unwrap_or(i64::MAX)
                    - i64::try_from(first.bytes).unwrap_or(i64::MAX),
                hours,
            )
        })
    }
}
