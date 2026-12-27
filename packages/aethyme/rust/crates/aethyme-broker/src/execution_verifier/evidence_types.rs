//! Verification outcomes and trusted evidence.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationOutcome {
    Passed,
    AssertionFailed,
    InfrastructureDeferred,
    Cancelled,
    TimedOut,
    Inconclusive,
    TamperingDetected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AssertionObservation {
    pub(super) id: String,
    pub(super) outcome: VerificationOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) stdout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) stderr: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EvidenceBody {
    pub(super) verification: String,
    pub(super) producer: String,
    pub(super) generation: String,
    pub(super) epoch: String,
    pub(super) revision: String,
    pub(super) execution: String,
    pub(super) candidate: String,
    pub(super) artifact: String,
    pub(super) output: String,
    pub(super) policy: String,
    pub(super) runtime: String,
    pub(super) image: String,
    pub(super) harness: String,
    pub(super) inventory: String,
    pub(super) profile: String,
    pub(super) result: VerificationOutcome,
    pub(super) assertions: Vec<AssertionObservation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceRef {
    pub id: RecordId,
    pub object: ObjectDigest,
}

/// Constructor is confined to observed verification or the local authority's
/// retained evidence journal. A signed-looking uploaded JSON file is just data.
#[derive(Debug)]
pub struct TrustedEvidence {
    pub(super) reference: EvidenceRef,
    pub(super) body: EvidenceBody,
    pub(super) issued_ms: i64,
    pub(super) expires_ms: i64,
}

impl TrustedEvidence {
    pub fn reference(&self) -> &EvidenceRef {
        &self.reference
    }
}
