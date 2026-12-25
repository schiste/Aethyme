//! Conservative reconciliation of the local promoted integration layer
//! with an externally advanced upstream ref.
//!
//! This module deliberately does not fetch. Operators decide when remote
//! state is current; reconciliation only inspects the named local ref.

use crate::broker::{Broker, BrokerOpError};
use crate::store::ReconciliationQueueUpdate;
use crate::types::{MergeQueueEntry, MergeStatus};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

mod apply;
mod candidate_layer;
mod checkout_head;
mod classify;
mod drift;
mod operator_resolutions;
mod plan;
mod plan_digest;
mod resolution_file;
mod template;
mod tracked_elsewhere;
mod unrecorded;

use candidate_layer::build_candidate_layer;
use candidate_layer::promoted_commit;
use candidate_layer::reconciliation_updates;
use classify::classify_automatic_entries;
use classify::classify_automatic_entries_within;
use classify::entry_report;
use operator_resolutions::load_operator_resolutions;
use operator_resolutions::validate_resolution_candidates;
use plan::build_reconciliation_plan;
use plan_digest::invalid_resolution;
use plan_digest::reconciliation_plan_digest;
use plan_digest::upstream_remote;
pub use resolution_file::IntegrationReconcileRecordedResolutionEvidence;
pub use resolution_file::IntegrationReconcileRecordedResolutionTemplate;
use resolution_file::IntegrationReconcileResolution;
pub use resolution_file::IntegrationReconcileResolutionAudit;
pub use resolution_file::IntegrationReconcileResolutionContract;
use resolution_file::IntegrationReconcileResolutionFile;
pub use resolution_file::IntegrationReconcileResolutionTemplate;
pub use resolution_file::IntegrationReconcileResolutionTemplateDocument;
pub use resolution_file::IntegrationReconcileTrackedElsewhere;
pub use resolution_file::IntegrationReconcileUnrecordedDisposition;
pub use resolution_file::IntegrationReconcileUnrecordedDispositionRule;
use resolution_file::IntegrationReconcileUnrecordedResolution;
pub use resolution_file::IntegrationReconcileUnrecordedResolutionAudit;
pub use resolution_file::IntegrationReconcileUnrecordedResolutionEvidence;
pub use resolution_file::IntegrationReconcileUnrecordedResolutionTemplate;
use template::build_resolution_template;
use tracked_elsewhere::prove_tracked_elsewhere;
use unrecorded::validate_unrecorded_resolutions;

#[derive(Debug, Clone)]
pub struct IntegrationReconcileOptions {
    pub upstream: String,
    pub apply: bool,
    pub resolution_file: Option<PathBuf>,
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationReconcileClassification {
    AlreadyLanded,
    SupersededUpstream,
    StillPending,
    GenuinelyConflicting,
    Ambiguous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationReconcileCommitOrigin {
    UpstreamOnlyExternalWork,
    RecordedPromotedWork,
    UnrecordedIntegrationCommit,
    PendingQueueEntry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationReconcileEquivalence {
    None,
    Exact,
    PatchEquivalent,
    Ambiguous,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct IntegrationReconcileCommit {
    pub commit: String,
    pub parents: Vec<String>,
    pub origin: IntegrationReconcileCommitOrigin,
    pub equivalence: IntegrationReconcileEquivalence,
    pub matching_commits: Vec<String>,
    pub patch_id: Option<String>,
    pub files: Vec<String>,
    pub content_empty: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue_entry_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue_status: Option<MergeStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unrecorded_resolution: Option<IntegrationReconcileUnrecordedResolutionAudit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replayed_commit: Option<String>,
    pub conflicts: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution_evidence: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct IntegrationReconcilePlan {
    pub common_base: String,
    pub commits: Vec<IntegrationReconcileCommit>,
}

impl IntegrationReconcileClassification {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AlreadyLanded => "already_landed",
            Self::SupersededUpstream => "superseded_upstream",
            Self::StillPending => "still_pending",
            Self::GenuinelyConflicting => "genuinely_conflicting",
            Self::Ambiguous => "ambiguous",
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct IntegrationReconcileEntry {
    pub queue_entry_id: i64,
    pub session_id: i64,
    pub classification: IntegrationReconcileClassification,
    pub old_merge_commit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_landing: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replayed_commit: Option<String>,
    pub files: Vec<String>,
    pub conflicts: Vec<String>,
    pub evidence: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operator_resolution: Option<IntegrationReconcileResolutionAudit>,
}

#[derive(Debug, serde::Serialize)]
pub struct IntegrationReconcileReport {
    pub branch: String,
    pub upstream_ref: String,
    pub local_main: String,
    pub upstream_head: String,
    pub old_integration: String,
    pub new_integration: String,
    pub safe: bool,
    pub applied: bool,
    pub plan: IntegrationReconcilePlan,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_digest: Option<String>,
    pub entries: Vec<IntegrationReconcileEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution_file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution_template: Option<IntegrationReconcileResolutionTemplate>,
    pub warnings: Vec<String>,
    pub next_action: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationDriftEntryState {
    AlreadyLanded,
    SupersededUpstream,
    Ambiguous,
    Unresolved,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct IntegrationDriftEntry {
    pub queue_entry_id: i64,
    pub session_id: i64,
    pub promotion_commit: String,
    pub state: IntegrationDriftEntryState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_landing: Option<String>,
    pub evidence: String,
}

/// Read-only explanation of a fetched-upstream/integration divergence.
///
/// This intentionally stops before replay simulation. It can prove that a
/// complete recorded layer is stale, but it never guesses that unmatched
/// work is safe to discard or labels it conflict-free.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct IntegrationDriftAssessment {
    pub upstream_ref: String,
    pub upstream_head: String,
    pub integration_head: String,
    pub entries: Vec<IntegrationDriftEntry>,
    pub unrecorded_commits: Vec<String>,
    pub chain_complete: bool,
    pub landed_entry_count: usize,
    pub ambiguous_entry_count: usize,
    pub unresolved_entry_count: usize,
    pub stale_only: bool,
    pub automatic_cleanup_safe: bool,
    pub explanation: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomaticIntegrationCleanupState {
    NotNeeded,
    Cleaned,
    Deferred,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AutomaticIntegrationCleanupReport {
    pub state: AutomaticIntegrationCleanupState,
    pub upstream_ref: String,
    pub upstream_head: String,
    pub old_integration: String,
    pub new_integration: String,
    pub cleaned_queue_entry_ids: Vec<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assessment: Option<IntegrationDriftAssessment>,
    pub explanation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_action: Option<String>,
}

/// The command that refreshed a verify-only integration branch (#352).
///
/// Historical: non-promoting repositories no longer maintain integration, so
/// nothing emits `broker.integration.refreshed` any more. The type documents
/// the payload of events already recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationRefreshTrigger {
    Start,
    Status,
    Submit,
    Sync,
}

/// One automatic advance of a verify-only integration branch onto the
/// fetched default branch; also the `broker.integration.refreshed` payload.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct IntegrationRefresh {
    pub trigger: IntegrationRefreshTrigger,
    pub branch: String,
    pub upstream_ref: String,
    pub from: String,
    pub to: String,
    pub cleaned_queue_entry_ids: Vec<i64>,
    pub explanation: String,
}

#[derive(Clone)]
struct Candidate {
    entry: MergeQueueEntry,
    merge_commit: String,
    old_parent: String,
    files: Vec<String>,
}

struct CandidateLayer {
    candidates: Vec<Candidate>,
    integration_layer: Vec<String>,
    described_chain_is_complete: bool,
}

struct LoadedOperatorResolutions {
    path: String,
    operator: String,
    resolutions: BTreeMap<i64, IntegrationReconcileResolution>,
    unrecorded_resolutions: BTreeMap<String, IntegrationReconcileUnrecordedResolution>,
}

/// What [`build_reconciliation_plan`] already read in bulk for a layered
/// commit, so [`reconcile_commit`] does not ask Git again one commit at a
/// time.
struct KnownCommit {
    parents: Vec<String>,
    patch_id: Option<String>,
    reaches_other_side: bool,
}

/// How long one remote read for `tracked_elsewhere` evidence may take.
const TRACKED_ELSEWHERE_REMOTE_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);

/// How a reconcile refusal names the commit it compared against upstream:
/// the primary checkout's HEAD. That is "local main" only when the checkout
/// is on the branch the upstream ref names. On any other branch, calling it
/// local main sent operators to inspect a main/upstream divergence that did
/// not exist (#463).
struct CheckoutHead {
    /// Short name for running text: "local main", or the checked-out branch.
    name: String,
    /// The name with its commit, for the warning.
    label: String,
    /// The fix when the checkout is not on the upstream's branch.
    switch_hint: Option<String>,
}
