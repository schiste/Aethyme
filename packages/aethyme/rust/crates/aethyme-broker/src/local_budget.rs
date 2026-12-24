//! Provisional Local budget reservation model (#668).
//! This records declared envelopes, not enforced process limits or invoices.
//! The future trusted executor must enforce a grant and provide usage receipts.
//! Host capacity grants remain in `resources::HostResourceCoordinator`.

use crate::collaboration_capture::OperationId;
use crate::collaboration_state::CollaborationStore;
use crate::local_target::{self as target, ControllerOwner, Phase, TargetError};
use crate::local_wave::{self as wave, WavePhase};
use aethyme_contracts::experimental_v0::{FieldKind, FieldSpec, Record, RecordId, RecordSchema};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod accounting;
mod attempts;
mod authorization;
mod closing;
mod delegation;
mod execution;
mod loading;
mod managed_resolution;
mod policy;
mod records;
mod refusals;
mod reporting;
mod reserving;
mod settlement;
mod states;
#[cfg(test)]
mod tests;
mod unit_math;
mod units;

use accounting::charge;
use accounting::guard;
use accounting::rows;
use accounting::sum;
use authorization::ObjectiveRecord;
#[cfg(test)]
use authorization::ProjectRecord;
pub use authorization::authorize_objective;
pub use authorization::configure_project;
use authorization::objective;
use authorization::project;
pub use closing::charged;
pub use closing::close;
pub use closing::reconcile;
pub use delegation::begin_attempt;
use delegation::children;
pub use delegation::delegate;
use delegation::owned;
pub use execution::admit;
pub(crate) use execution::authorize_execution;
pub use execution::begin_managed_resolution;
pub(crate) use execution::execution_guard;
pub use loading::load;
use loading::load_conn;
use records::decode;
use records::id;
use records::record;
use refusals::current;
use refusals::reject_generic_resolution;
use refusals::reject_overrun;
pub use reporting::STATUS_RESERVATION_LIMIT;
pub use reporting::status;
use reserving::duplicate;
use reserving::insert;
use reserving::nonce_key;
pub use reserving::reserve;
use settlement::charge_usage;
pub(crate) use settlement::execution_unknown;
pub use settlement::mark_unknown;
pub use settlement::settle;
use states::nonce_lookup_outcome;

const SCHEMA_NAME: &str = "aethyme.local-budget/provisional-v0";

static SCHEMA: RecordSchema = RecordSchema {
    name: SCHEMA_NAME,
    fields: &[FieldSpec {
        name: "spec",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

const MAX_LINEAGE_DEPTH: usize = 8;

const MAX_LINEAGE_RECORDS: i64 = 4096;

/// Conservative cumulative envelope units. Memory/disk/slot amounts are not
/// reclaimed automatically after a lease expires or a process disappears.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Units {
    pub time_ms: i64,
    pub memory_bytes: i64,
    pub disk_bytes: i64,
    pub model_requests: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub spend_microunits: i64,
    pub slots: i64,
    pub previews: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectPolicy {
    pub authorization: String,
    pub price_profile: String,
    pub cap: Units,
    pub recovery_headroom: Units,
    pub mandatory_headroom: Units,
    pub max_root_reservations: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkKind {
    Composition,
    Verification,
    OptionalAnalysis,
    Recovery,
    Resolution,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub nonce: String,
    pub recipe: String,
    pub kind: WorkKind,
    pub units: Units,
    pub max_attempts: u32,
    pub deadline_ms: i64,
}

/// Selects whether an issuer admits work against a root allowance or
/// subdivides an existing parent allowance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmissionRoute {
    Direct,
    Delegated { parent: RecordId },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReservationSpec {
    issuer: String,
    target: String,
    revision: String,
    wave: String,
    objective: String,
    project_policy: String,
    objective_policy: String,
    request: Request,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Reserved,
    PartlyConsumed,
    CompletionPending,
    Consumed,
    ReleasedUnused,
    ConsumptionUnknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reservation {
    pub id: RecordId,
    pub root: RecordId,
    pub state: State,
    pub allocated: Units,
    pub spent: Units,
    pub attempts: u32,
    pub version: i64,
    /// A reported overrun remains visible and blocks new project admission.
    pub observed_overrun: Option<Units>,
    pub receipt: Option<RecordId>,
    spec: ReservationSpec,
}

/// Bounded read-only view for an operator reconciling a lost command response.
/// These are declared ledger amounts and states, not measured process usage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReservationStatus {
    pub id: String,
    pub root: String,
    pub parent: Option<String>,
    pub target: String,
    pub revision: String,
    pub wave: String,
    pub objective: String,
    pub nonce: String,
    pub recipe: String,
    pub kind: WorkKind,
    pub deadline_ms: i64,
    pub phase: State,
    pub allocated: Units,
    pub charged: Units,
    pub spent: Units,
    pub attempts: u32,
    pub max_attempts: u32,
    pub version: i64,
    pub observed_overrun: Option<Units>,
    pub receipt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ObjectiveStatus {
    pub authorization: String,
    pub policy: String,
    pub cap: Units,
    pub root_charged: Units,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BudgetStatus {
    pub target: String,
    pub issuer: String,
    pub revision: Option<String>,
    pub objective_authorization: Option<String>,
    pub project_policy: String,
    pub project: ProjectPolicy,
    pub project_root_charged: Units,
    pub objectives: Vec<ObjectiveStatus>,
    pub reservations: Vec<ReservationStatus>,
    pub reservation_count: u64,
    pub reservations_truncated: bool,
    pub selected_reservation: Option<ReservationStatus>,
    pub nonce_lookup: Option<NonceLookupStatus>,
}

/// Bounded, read-only reconciliation for a dispatch command whose stdout was
/// lost. A nonce lookup never retries or resumes the associated work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NonceLookupStatus {
    pub nonce: String,
    pub outcome: NonceLookupOutcome,
    /// At most two rows are returned. The schema makes nonce unique; an
    /// ambiguous result is a defensive signal for a corrupt or legacy ledger.
    pub matches: Vec<ReservationStatus>,
}

/// Immutable command identity for the Local managed-resolution entrypoint.
/// Every submitted reference is re-read and checked against the current owner
/// and wave before a new budget attempt can be admitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedResolutionCommand {
    pub wave: RecordId,
    pub expected_version: i64,
    pub request: crate::resolution::RecordRef,
    pub source: crate::resolution::RecordRef,
    pub client_key: OperationId,
    pub envelope: Units,
    pub limits: crate::resolution::DispatchLimits,
    pub deadline_ms: i64,
}

/// Status returned for an existing managed key. It reports the retained
/// ledger state only; it never carries a permit or authorizes redispatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManagedResolutionStatus {
    pub reservation: String,
    pub phase: State,
    pub reservation_attempt: u32,
    pub reservation_version: i64,
    pub shared_attempt: u32,
    pub async_state: String,
    pub outcome: Option<String>,
}

/// Result of asking the validated Local managed-resolution route to start.
/// This build registers no production adapter, so new commands return
/// `AdapterUnavailable` before any reservation or shared charge is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ManagedResolutionOutcome {
    AdapterUnavailable,
    DispatchAcknowledged(ManagedResolutionStatus),
    StatusOnly(ManagedResolutionStatus),
    StaleUnknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NonceLookupOutcome {
    NotFound,
    Found,
    Ambiguous,
}

/// A non-cloneable attempt identity. This is a model dispatch permit, not an
/// executor capability, verification receipt or permission to publish source.
#[derive(Debug)]
pub struct Attempt {
    reservation: RecordId,
    version: i64,
    number: u32,
    remaining: Units,
    pub(crate) epoch: crate::local_authority::Epoch,
    pub(crate) project_dir: std::path::PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum BudgetError {
    #[error("invalid budget ledger: {0}")]
    Invalid(String),
    #[error("budget arithmetic overflow or underflow")]
    Arithmetic,
    #[error("immutable budget authorization or idempotency key differs")]
    Immutable,
    #[error("resolution reservations require the managed-resolution route")]
    ResolutionRoute,
    #[error("budget unavailable in {0}")]
    Capacity(&'static str),
    #[error("reservation missing")]
    Missing,
    #[error("reservation has outstanding or unknown work")]
    Pending,
    #[error("reservation or attempt is stale")]
    Stale,
    #[error("receipt identity was already assigned to another accounting observation")]
    ReceiptReplay,
    #[error("retry allowance exhausted")]
    AttemptsExhausted,
    #[error("measured usage exceeded its reserved envelope; consumption remains unknown")]
    UsageExceeded,
    #[error(transparent)]
    Target(#[from] TargetError),
    #[error(transparent)]
    Wave(#[from] wave::WaveError),
    #[error(transparent)]
    Sensitive(#[from] crate::collaboration_sensitive::SensitiveError),
    #[error(transparent)]
    Resolution(#[from] crate::resolution::ResolutionError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}
