//! What eviction considers, and why.

use super::*;

/// Why something is proposed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// Older than its class allows.
    Expired,
    /// Its class or root is over budget, or a volume is below its floor.
    OverBudget,
}

/// One proposed removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub class: Class,
    pub root_kind: RootKind,
    /// The entry's root, and the path relative to it.
    pub root: PathBuf,
    pub relative: String,
    pub bytes: u64,
    /// The most recent change the measurement saw (0 when unknown).
    pub newest_ms: u64,
    pub reason: Reason,
    /// Recovery archives expiring by age: when they expire.
    pub expires_ms: Option<u64>,
    /// Recovery archives expiring by age: `[budget] expire_unlanded_archives`
    /// lets one holding unlanded work go too.
    pub allow_unlanded: bool,
}

impl Candidate {
    pub fn path(&self) -> PathBuf {
        self.root.join(&self.relative)
    }

    /// How it is named in reports: class and path inside Aethyme's root.
    pub fn label(&self) -> String {
        format!("{}:{}", self.class.as_str(), self.relative)
    }
}

pub(crate) fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
