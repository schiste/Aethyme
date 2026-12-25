//! The debris plan and what an apply reports.

use super::*;

/// Whether the run that owns a resource is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DebrisOwner {
    /// The owning gate run is verifiably over: removable.
    Dead,
    /// The owning gate run is still going.
    Live,
    /// The doctor cannot tell; never removed.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DebrisAction {
    /// `doctor apply` removes it.
    Remove,
    /// Listed only; the command in `clear` (if any) is the operator's call.
    Report,
}

/// One item of debris, from any store.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DebrisItem {
    pub id: String,
    /// `container`, `volume`, `stale_worktree`, or a blocker kind
    /// (`operation`, `resource_lease`, ...).
    pub kind: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    pub owner: DebrisOwner,
    pub action: DebrisAction,
    pub reason: String,
    /// The command that clears it by hand, when the doctor does not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear: Option<String>,
}

/// The container runtime the plan asked, if any.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DebrisRuntime {
    pub name: String,
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `broker doctor plan`: every debris item across stores, and the digest
/// `doctor apply --confirm` must repeat.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DebrisPlan {
    pub schema_version: u32,
    pub digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<DebrisRuntime>,
    pub items: Vec<DebrisItem>,
    pub removable_count: usize,
    /// Stores the plan could not read. Never empty-means-clean.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unavailable: Vec<crate::BlockerSourceError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paired_recovery: Option<crate::PairedRecovery>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DebrisRemoval {
    pub id: String,
    pub removed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DebrisApplyReport {
    pub digest: String,
    pub removals: Vec<DebrisRemoval>,
    /// Items left in place: live or unknown owners and report-only kinds.
    pub kept: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DebrisApplyOutcome {
    Applied(DebrisApplyReport),
    /// The plan changed since it was reviewed; nothing was removed.
    StaleDigest {
        expected: String,
        current: String,
    },
}
