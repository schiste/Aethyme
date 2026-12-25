//! The views of one charged attempt.

use super::*;

/// One exact `(snapshot, path)` exposed to an external session. Missing paths
/// are explicit entries; a present file carries its archived size and digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputManifestEntry {
    pub snapshot: SourceSnapshotId,
    pub path: String,
    pub kind: Option<EntryKind>,
    pub bytes: u64,
    pub sha256: Option<String>,
}

/// Durable bounded input manifest returned with a newly started attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolutionInputManifest {
    pub sha256: String,
    pub entries: Vec<InputManifestEntry>,
}

/// Recoverable view of one charged attempt. The request object and input
/// digest bind the session to the exact archived request and its retained
/// source snapshots; they are never reconstructed from caller-held data.
#[derive(Debug, Clone)]
pub struct ResolutionAttemptStatus {
    pub token: String,
    /// Provenance label only; this low-level ledger does not grant authority.
    pub session_label: String,
    pub attempt: u32,
    pub request: RecordRef,
    pub request_sha256: String,
    pub input_sha256: String,
    pub input_manifest_sha256: String,
    pub limits: DispatchLimits,
    pub response_sha256: Option<String>,
    pub state: ResolutionAttemptState,
    pub outcome: Option<String>,
    pub detail: Option<String>,
    pub result: Option<RecordRef>,
}

/// A settled resolver result reconstructed from its durable ledger and
/// canonical group record. The candidate is still unverified and grants no
/// authority to skip the controller's fresh gates.
#[derive(Debug, Clone)]
pub struct UnverifiedSynthesis {
    pub status: ResolutionAttemptStatus,
    pub request: ResolutionRequest,
    pub candidate: Candidate,
    pub group_record: RecordRef,
    pub input_manifest: ResolutionInputManifest,
}

/// Historical provenance for an accepted synthesized source. It validates
/// archive and ledger bindings without a repository, provider query, or
/// authority grant. The candidate remains unverified; callers must bind it
/// to the exact accepted completion and retained Local selection.
#[derive(Debug, Clone)]
pub(crate) struct RetainedSynthesisProof {
    pub status: ResolutionAttemptStatus,
    pub request: ResolutionRequest,
    pub group_record: RecordRef,
    pub candidate_subject: SourceSnapshotId,
    pub candidate_commit: CommitOid,
    pub input_manifest: ResolutionInputManifest,
}

impl ResolutionAttemptStatus {
    /// Public, read-only status shape. `session_label` is explicitly
    /// provenance and never authenticates a caller or agent.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "schema": "aethyme.resolution-attempt-status/experimental-v0",
            "token": self.token,
            "session_label": self.session_label,
            "session_label_kind": "provenance_only",
            "attempt": self.attempt,
            "request": {
                "record_id": self.request.id.as_str(),
                "object_sha256": self.request.object.hex(),
            },
            "request_sha256": self.request_sha256,
            "input_sha256": self.input_sha256,
            "input_manifest_sha256": self.input_manifest_sha256,
            "limits": self.limits,
            "response_sha256": self.response_sha256,
            "state": self.state.code(),
            "outcome": self.outcome,
            "detail": self.detail,
            "result": self.result.as_ref().map(|record| serde_json::json!({
                "record_id": record.id.as_str(),
                "object_sha256": record.object.hex(),
            })),
        })
    }
}

/// Result of beginning with a caller-stable idempotency key. Only `Started`
/// carries the request for explicit operator-mediated export. Repeating a key
/// returns `Existing` with status only, so it cannot redispatch the attempt.
#[derive(Debug, Clone)]
pub enum BeginResolutionAttempt {
    Started {
        status: ResolutionAttemptStatus,
        request: Box<ResolutionRequest>,
        input_manifest: ResolutionInputManifest,
    },
    Existing(ResolutionAttemptStatus),
    BudgetExhausted(Allowance),
}

pub(super) type ExistingAttemptRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
);
