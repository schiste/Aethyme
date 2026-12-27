//! The scope, blockers and last report of a sweep.

use super::*;

/// Which caller is sweeping, which decides the budget and what may skip it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArtifactSweepScope {
    /// Broker open: a small fixed budget that disk pressure never scales,
    /// respecting both the cadence and the partial-pass spacing.
    Inline,
    /// An explicit reclaim command: the policy budget scaled by disk
    /// pressure, ignoring cadence and spacing.
    Drain,
    /// Finish: drain the artifact backlog without whole-checkout cleanup.
    FinishDrain,
    /// Detached recovery: the policy budget scaled by disk pressure, ignoring
    /// cadence and spacing, and without whole-checkout cleanup.
    AutomaticContinuation,
    /// The targeted pass over one just-closed session.
    ClosedSession(i64),
}

impl ArtifactSweepScope {
    pub(in super::super) fn label(self) -> String {
        match self {
            Self::Inline => "inline".into(),
            Self::Drain => "drain".into(),
            Self::FinishDrain => "finish_drain".into(),
            Self::AutomaticContinuation => "automatic_continuation".into(),
            Self::ClosedSession(session_id) => format!("closed_session:{session_id}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactSweepBlockerExample {
    pub path: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactSweepBlockerSummary {
    /// Exact number of distinct blocked paths/reasons found in this pass.
    pub total: usize,
    /// Exact count per reason, computed before examples are capped.
    pub by_reason: BTreeMap<String, usize>,
    /// Number of blockers omitted from the bounded example list.
    pub omitted_examples: usize,
    pub examples: Vec<ArtifactSweepBlockerExample>,
}

/// Durable, identity-scoped snapshot of the most recent sweep attempt.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactSweepLastReport {
    pub at_ms: i64,
    pub scope: String,
    /// Completion covers the artifact cache lane. Whole-checkout cleanup has
    /// its separate report on explicit sweep output.
    pub complete: bool,
    pub directories_reclaimed: usize,
    pub entries_reclaimed: usize,
    /// Logical regular-file lengths observed before entries whose unlink later
    /// succeeded. Concurrent writers can change lengths between observation
    /// and unlink; preparation-cache bytes are reported separately.
    pub observed_logical_file_bytes: u64,
    /// False when preparation recovery or tree removal could not account for
    /// all progress. A partial tree-removal error does not expose its byte
    /// counter.
    pub bytes_accounting_complete: bool,
    pub preparation_cache_bytes_reclaimed: u64,
    pub blockers: ArtifactSweepBlockerSummary,
    /// The last detached worker run's pacing telemetry. Stored under its own
    /// key and attached on read, so the persisted report keeps the shape older
    /// binaries parse; absent until a paced worker has run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattended_pacing: Option<UnattendedPacingSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ArtifactSweepOutcome {
    pub directories_reclaimed: usize,
    pub entries_reclaimed: usize,
    /// Logical regular-file lengths observed before entries whose unlink later
    /// succeeded. Concurrent writers can change lengths between observation
    /// and unlink; preparation-cache bytes are reported separately.
    pub observed_logical_file_bytes: u64,
    /// Separately reported source so cache recovery remains auditable.
    pub preparation_cache_bytes_reclaimed: u64,
    pub bytes_accounting_complete: bool,
    pub blockers: ArtifactSweepBlockerSummary,
    /// Completion covers the artifact cache lane; auto-cleanup has its own
    /// report and is not folded into this flag.
    pub complete: bool,
    /// The checkout auto-cleanup pass that ran in this sweep (#588), if any.
    pub auto_cleanup: Option<crate::AutoCleanupReport>,
    /// The pass examined every closed session of its lap (no budget stopped
    /// it) and the lap is still incomplete: what remains are queued
    /// interrupted removals or blockers, not unvisited sessions. Another
    /// pass right away would walk the same sessions again.
    pub lap_exhausted: bool,
}

impl ArtifactSweepOutcome {
    pub(in super::super) fn no_work(
        complete: bool,
        auto_cleanup: Option<crate::AutoCleanupReport>,
    ) -> Self {
        Self {
            directories_reclaimed: 0,
            entries_reclaimed: 0,
            observed_logical_file_bytes: 0,
            preparation_cache_bytes_reclaimed: 0,
            bytes_accounting_complete: true,
            blockers: ArtifactSweepBlockerSummary::default(),
            complete,
            auto_cleanup,
            lap_exhausted: false,
        }
    }
}
