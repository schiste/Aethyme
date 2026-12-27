//! The policy, specification and state of a wave.

use super::*;

/// Fixed at admission. Aging gives old or large groups a dedicated wave;
/// readiness order never changes when a notification is repeated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WavePolicy {
    pub batch_width: usize,
    pub max_group: usize,
    pub debounce_ms: i64,
    pub age_promotion_ms: i64,
    pub drift_rechecks: u32,
}

impl Default for WavePolicy {
    fn default() -> Self {
        Self {
            batch_width: 3,
            max_group: 1024,
            debounce_ms: 200,
            age_promotion_ms: 5000,
            drift_rechecks: 2,
        }
    }
}

impl WavePolicy {
    pub(super) fn validate(self) -> Result<(), WaveError> {
        if self.batch_width == 0
            || self.batch_width > 1024
            || self.max_group < self.batch_width
            || self.max_group > 1024
            || self.debounce_ms < 0
            || self.debounce_ms > 60_000
            || self.age_promotion_ms < self.debounce_ms
            || self.age_promotion_ms > 3_600_000
            || self.drift_rechecks > 10
        {
            return Err(WaveError::Invalid("wave policy bounds".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaveSpec {
    pub target: String,
    pub issuer: String,
    pub revision: String,
    pub objective_authorization: String,
    pub sequence: i64,
    pub baseline: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_completion: Option<String>,
    pub selected: Vec<String>,
    pub policy: WavePolicy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WavePhase {
    Frozen,
    Composing,
    Verifying,
    Accepted,
    Blocked,
    Unsupported,
    NoChange,
    OutcomeUnknown,
    Stopped,
    TargetDrift,
}

impl WavePhase {
    pub(super) fn parse(value: &str) -> Result<Self, WaveError> {
        serde_json::from_value(serde_json::Value::String(value.into()))
            .map_err(|_| WaveError::Invalid("stored wave phase".into()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wave {
    pub id: RecordId,
    pub spec: WaveSpec,
    pub phase: WavePhase,
    pub candidate_snapshot: Option<SourceSnapshotId>,
    pub candidate_commit: Option<CommitOid>,
    pub recipe_object: Option<ObjectDigest>,
    /// The exact request created for a real composer conflict or trusted
    /// failed check. The row stores both pieces because record IDs do not
    /// locate their archive bytes on their own.
    pub resolution_request: Option<resolution::RecordRef>,
    /// Exact inputs and result of the original composition, retained so a
    /// later controller invocation can build a request without recomposing.
    pub composition_source: Option<resolution::RecordRef>,
    /// An exact settled synthesized result attached after Local verification
    /// was requested. This remains unverified until fresh trusted gates run.
    pub resolution_result: Option<resolution::RecordRef>,
    pub detail: Option<String>,
    pub composition_ms: i64,
    pub drift_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    WaitingForInput { missing: Vec<String> },
    Debouncing { until_ms: i64 },
    Existing(Wave),
    Frozen(Wave),
    Blocked { detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Run {
    Waiting(Admission),
    RequiresVerification(Wave),
    RequiresReconciliation(Wave),
    Blocked(Wave),
}
