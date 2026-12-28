//! Session-facing broker operations: the API `aethyme broker ...` wraps.
//!
//! Combines the git service layer with the store. Attach-first: `adopt`
//! is the primary registration path; `start_agent` layers worktree
//! creation + subprocess spawn on the same session model. No code here
//! may assume the broker owns the agent process.

use crate::PromoteConfig;
use crate::error::BrokerError;
use crate::git::{GitError, GitRepo};
use crate::graph_impact::{
    GRAPH_IMPACT_MAX_DEPTH, GRAPH_IMPACT_MAX_NODES, GRAPH_IMPACT_RESULT_LIMIT, GraphImpactMode,
    GraphImpactProvider, GraphImpactQuery, GraphImpactReport, GraphImpactStatus,
    GraphStoreImpactProvider,
};
use crate::session_abandonment::SessionActivity;
use crate::store::BrokerStore;
use crate::types::{
    Advisory, AdvisoryList, GateStatus, LeaseKind, MergeQueueEntry, MergeStatus, NewAdvisory,
    NewSession, Session, SessionContext, SessionNote, SessionNoteList, SessionOrigin,
    SessionRepresentation, SessionStatus,
};
use crate::version::{VersionDriftReport, VersionDriftStatus};
use crate::worktree_reconcile::WorktreeReconciliation;
pub(crate) use aethyme_refs::{AethymeRefsReport, DUE_KEY as AETHYME_REFS_DUE_KEY};
#[cfg(test)]
pub(crate) use leases::{
    AFTER_SECOND_LOOK, BEFORE_ACTIVITY_PROBE, BEFORE_CLOSE_CAS, BEFORE_LANDED_RECHECK,
    DEADLINE_AT_LATE_PROBE, EARLY_LOOK_UNREADABLE, LANDED_PROOF_TIMEOUTS_KEY,
    UNDER_OPERATION_CLAIM, doubled_proof_budget, landed_proof_session_budget_for_test,
};
pub(crate) use leases::{
    AbandonedSessionCloseOutcome, AbandonmentKeepReason, LandedProof, LandedSessionDecline,
    long_proof_grant, validate_session_commit_args,
};
pub use owners::{CommitOwner, MAX_OWNER_COMMITS, OwnedCommit, OwnersReport};
pub(crate) use park::{
    PARK_IDLE_AFTER_MS, command_restores_parked_checkout, parked_checkout_in, parked_session_ids_in,
};
pub(crate) use retire::StaleTrashReconcile;
#[cfg(test)]
pub(crate) use retire::TRASH_CATCHUP_LOCK_FILE;
pub(crate) use retire::retirement_lane_lock_path;
pub(crate) use retire::retirement_trashed_session_ids_in;
pub(crate) use retire::{
    TRASH_CATCHUP_MAX_LAPS, TrashCatchupBounds, TrashCatchupEnd, restore_incomplete_reason,
    take_last_checkout_restore,
};
use scope_capture::derive_task_context;
pub use scope_capture::{ScopeCaptureReport, TaskContext};
pub(crate) use scratch::SessionScratch;
#[cfg(test)]
pub(crate) use scratch::scratch_instruction;
use sha2::{Digest, Sha256};
pub(super) use status_helpers::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::{
    fs::File,
    io::{Read, Write},
};
#[cfg(test)]
pub(crate) use strip::venv_unexpected_names;
pub(crate) use tombstone::{is_checkout_tombstone, may_be_retired_checkout, restore_command};

mod adopt_types;
mod aethyme_refs;
mod affected_gates;
mod archive_bound;
mod checkpoint;
mod cleanup;
mod cleanup_advice;
mod cleanup_types;
mod context_warmup;
mod doctor_types;
mod finish;
mod finish_handoff;
mod finish_report;
mod gate_advice;
pub(crate) mod gate_trust;
mod gates;
mod lease_paths;
mod lease_types;
mod leases;
mod leftover_advice;
pub(crate) mod lifecycle;
mod missing_checkout;
mod op_error;
mod open_option_overrides;
mod open_options;
mod owners;
mod ownership;
mod park;
#[cfg(test)]
mod pid_liveness_tests;
mod remote_heads;
mod retention_types;
mod retire;
mod retire_deadline;
mod retirement_advice;
mod retirement_keep_advice;
mod scope_capture;
mod scratch;
pub(crate) mod semantic_patch;
mod snapshot;
#[cfg(test)]
mod start_agent_tests;
mod start_types;
mod status;
mod status_helpers;
mod status_types;
mod storage_context;
mod strip;
mod strip_idle;
#[cfg(test)]
mod tests;
mod tombstone;
mod trash_advice;
mod unprovable_advice;
mod worktree_root;

pub use adopt_types::AdoptBaseFreshness;
pub use adopt_types::AdoptBaseFreshnessRelation;
pub use adopt_types::AdoptCarriedOwnership;
pub use adopt_types::AdoptIntegrationDrift;
pub use adopt_types::AdoptIntegrationRelation;
pub use adopt_types::AdoptIntegrationSync;
pub use adopt_types::AdoptIntegrationSyncOutcome;
pub use adopt_types::AdoptMode;
pub use adopt_types::AdoptOptions;
pub use adopt_types::AdoptOutcome;
pub use adopt_types::AdoptReport;
pub(crate) use affected_gates::AffectedGatePhaseTimings;
pub(crate) use affected_gates::AffectedGatesReport;
pub(crate) use affected_gates::GATES_AFFECTED_PHASE_BUDGET_MS;
pub use checkpoint::CheckpointRecoveryAction;
pub use checkpoint::CheckpointRefusalCode;
pub use checkpoint::RepairReport;
pub use checkpoint::SessionCheckpointApplyReport;
pub use checkpoint::SessionCheckpointRecoveryPlan;
use checkpoint::finish_checkpoint_recovery_plan;
use checkpoint::record_checkpoint_refusal;
use cleanup_advice::push_auto_cleanup_advice;
use cleanup_advice::push_environment_minimum_advice;
pub use cleanup_types::CLEANUP_PLAN_SCHEMA_VERSION;
pub use cleanup_types::CleanupDisposition;
pub use cleanup_types::CleanupPlan;
pub use cleanup_types::CleanupProvenance;
pub use cleanup_types::CleanupRepresentation;
pub use cleanup_types::CleanupWorktreePlan;
pub use cleanup_types::HEALTH_CHECK_ELIGIBILITY_BUDGET;
use cleanup_types::RecordedRepresentationEvidence;
pub use doctor_types::DoctorRepairStatus;
pub use doctor_types::DoctorReport;
use doctor_types::RECENT_COMMAND_FAILURE_LIMIT;
use doctor_types::RECENT_COMMAND_FAILURE_WINDOW_MS;
pub use doctor_types::RecentCommandFailure;
pub use doctor_types::VersionRepairReport;
pub use doctor_types::VersionRepairStep;
use doctor_types::recent_command_failure;
pub use finish_handoff::FinishCleanupHandoff;
pub use finish_handoff::FinishGateCacheSource;
pub use finish_handoff::FinishGateRun;
pub use finish_handoff::FinishGraphIntegrity;
pub use finish_handoff::FinishHandoff;
pub use finish_handoff::SessionHandoffReport;
pub use finish_report::FinishCleanupReport;
pub use finish_report::FinishDelivery;
pub use finish_report::FinishLease;
pub use finish_report::FinishLeaseState;
pub use finish_report::FinishOptions;
pub use finish_report::FinishPendingWork;
pub use finish_report::FinishReport;
pub use finish_report::FinishStatus;
pub use finish_report::RepresentationScan;
pub use gate_advice::RepairAction;
pub use gate_advice::RepairGateSelection;
pub use gate_advice::RepairSource;
pub use gate_advice::SemanticGateAdvice;
pub use gate_advice::SemanticGateSelection;
pub use gate_advice::SemanticGateSource;
pub use gate_advice::SemanticGateSourceStatus;
pub use gate_advice::SemanticGateSuggestionChain;
use lease_paths::lease_plan_overlap_order;
pub(crate) use lease_paths::normalize_lease_path;
use lease_paths::normalize_planned_paths;
pub use lease_types::LeaseBlocker;
pub use lease_types::LeaseClaimReport;
pub(crate) use lease_types::LeaseHolders;
pub use lease_types::LeaseOverlapRelation;
pub use lease_types::LeasePathPlan;
pub use lease_types::LeasePlan;
pub use lease_types::LeasePlanOverlap;
use leftover_advice::leftover_integration_advice;
use leftover_advice::stalled_submit_advice;
pub use op_error::BrokerOpError;
pub use open_options::BrokerOpenOptions;
pub use ownership::GuardedExecReport;
pub use ownership::OwnershipAuditReport;
use ownership::snapshot_path_identities;
use ownership::working_path_identity;
pub use retention_types::CleanupRetention;
pub use retention_types::CleanupSweepFailure;
pub use retention_types::CleanupSweepReport;
pub use retention_types::RetentionConfigStatus;
use retirement_advice::push_checkout_retirement_advice;
use retirement_advice::push_retirement_lane_advice;
use retirement_keep_advice::push_retirement_keeps_advice;
use retirement_keep_advice::push_retirement_sandboxed_advice;
#[cfg(test)]
use retirement_keep_advice::sandboxed_advice_severity;
pub use start_types::AgentView;
pub use start_types::BypassedIntegration;
pub use start_types::IntegrationBypassReason;
pub(crate) use start_types::SessionBaseObservation;
pub use start_types::SessionStartBase;
pub use start_types::SessionStartBaseEvidence;
pub use start_types::StartAgentReport;
pub use start_types::StartReport;
pub(crate) use start_types::TimedStartReport;
pub(crate) use status_types::FenceTrigger;
pub use status_types::IntegrationLiveSession;
pub use status_types::IntegrationMovementNotice;
pub use status_types::PendingOperationView;
pub use status_types::PromotedConflict;
use status_types::REVIEW_REFUSAL_STATUS_LIMIT;
pub use status_types::ReviewRefusalView;
pub(crate) use status_types::RoutineStatusContext;
pub use status_types::StatusAdvice;
pub use status_types::StatusAdviceSeverity;
pub use status_types::StatusBrief;
pub use status_types::StatusIntegrationRelation;
pub use status_types::StatusQueueHistory;
pub use status_types::StatusSummary;
pub use status_types::StatusView;
use status_types::SummaryIntegration;
pub(crate) use storage_context::ArtifactSweepNamespaceRegistration;
pub(crate) use storage_context::BrokerStorageContext;
pub(crate) use storage_context::PreparationCachePlacementRootGuard;
pub(crate) use storage_context::PreparationCacheRootBinding;
pub(crate) use storage_context::PreparationCacheRootGuard;
pub(crate) use storage_context::PreparationCacheRootState;
use trash_advice::push_trash_backlog_advice;
use trash_advice::push_trash_identity_changed_advice;
use unprovable_advice::push_landed_proof_unprovable_advice;
pub(crate) use unprovable_advice::unprovable_advice_evidence;
pub(crate) use worktree_root::WORKTREE_ROOT_MARKER;
pub use worktree_root::WORKTREE_ROOT_SCHEMA_VERSION;
pub use worktree_root::WorktreePlacement;
pub(crate) use worktree_root::WorktreeRootMarker;
pub use worktree_root::WorktreeRootPlan;
pub use worktree_root::WorktreeRootSource;

/// Idle/stale thresholds for activity-derived liveness (issue #9).
/// Configurable via `.aethyme/config.toml` in a later phase; constants
/// for now, chosen so an agent "thinking" for a few minutes stays active.
pub(crate) const IDLE_AFTER_MS: i64 = 10 * 60 * 1000;

const STALE_AFTER_MS: i64 = 2 * 60 * 60 * 1000;

/// End-to-end interactive inspection budget. Status, doctor and worktree
/// reports share this cap across their growing Git and retention phases; a
/// phase that does not fit is named in the returned report (#460).
const STATUS_INSPECTION_BUDGET: std::time::Duration = std::time::Duration::from_secs(7);

fn status_inspection_budget() -> std::time::Duration {
    std::env::var("AETHYME_STATUS_INSPECTION_BUDGET_MS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(std::time::Duration::from_millis)
        .map_or(STATUS_INSPECTION_BUDGET, |budget| {
            budget.min(STATUS_INSPECTION_BUDGET)
        })
}

pub const SESSION_NOTE_MAX_BYTES: usize = 1_000;

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SubmissionPlanTestPhase {
    PreflightPlanReady,
    ConsumerStarting,
    /// The consumer has validated (or read) the history view, before it
    /// plans and replays.
    ConsumerViewChecked,
    BaseTreeCaptured,
    /// The one rebuild has replayed and captured the base tree, before its
    /// view is validated.
    RebuildBaseTreeCaptured,
}

#[cfg(test)]
pub(crate) type SubmissionPlanTestObserver =
    std::sync::Arc<dyn Fn(SubmissionPlanTestPhase) + Send + Sync>;

#[cfg(test)]
pub(crate) type WorktreeLifecycleTestObserver = std::sync::Arc<dyn Fn(&Path) + Send + Sync>;

/// One broker instance per repository: git handle on the main checkout +
/// the shared store. Open from ANY path inside the repo (including a
/// linked worktree) — state always resolves to the main checkout.
pub struct Broker {
    repo: GitRepo,
    store: BrokerStore,
    main_root: PathBuf,
    graph_impact_provider: Box<dyn GraphImpactProvider>,
    storage_context: BrokerStorageContext,
    host_operation_db_path: Option<PathBuf>,
    worktree_root_override: Option<PathBuf>,
    /// Exact executable implementing the private supervisor protocol for embedders.
    agent_supervisor_executable: Option<PathBuf>,
    /// Where a preparation step's stdout is forwarded; stdout unless the
    /// caller keeps its own stdout for one JSON document.
    preparation_stdout: crate::preparation::step_output::Forward,
    /// Test-only host state directory for collaboration state (#660).
    collaboration_state_override: Option<PathBuf>,
    /// Set only while a bounded eligibility pass runs: the landing search
    /// stops at it instead of finishing one expensive worktree long past the
    /// pass's budget (#460).
    landing_deadline: std::cell::Cell<Option<std::time::Instant>>,
    /// Complete landing verdicts of exact commit pairs, kept for this
    /// broker's life so the repeated laps of one long-lived pass (gc) do not
    /// search the same (head, target) pair again; see
    /// [`Broker::landing_on_delivery_targets`].
    landing_verdicts: std::cell::RefCell<crate::representation::LandingVerdictCache>,
    /// The ownership re-proof the last resumed interrupted finish cleanup
    /// needed, set by that removal and read once by `finish` for its report.
    cleanup_ownership_reproof: std::cell::Cell<Option<&'static str>>,
    /// Set only while a bulk cleanup pass runs: what each remote listed, so
    /// the pass asks a remote once rather than once per ref it checks.
    remote_heads: std::cell::RefCell<Option<remote_heads::RemoteHeadsSnapshot>>,
    /// The main repository's Git common directory, read once: ownership
    /// checks ask for it twice per closed worktree, and each ask was a
    /// `rev-parse` subprocess (#460). Only a successful read is kept.
    main_common_dir: std::cell::OnceCell<PathBuf>,
    /// Registered durable namespace for artifact-sweep state, derived from
    /// the exact storage context captured by this broker.
    pub(crate) artifact_sweep_namespace: std::cell::OnceCell<String>,
    /// Per-instance synchronization seam for the submit-plan reuse tests.
    #[cfg(test)]
    pub(crate) submission_plan_test_observer: Option<SubmissionPlanTestObserver>,
    /// Test-only observation point immediately before a worktree lifecycle
    /// operation waits for the repository-wide lifecycle lock.
    #[cfg(test)]
    pub(crate) worktree_lifecycle_test_observer: Option<WorktreeLifecycleTestObserver>,
}

#[cfg(test)]
mod sandboxed_advice_tests {
    use super::*;

    const DAY_MS: i64 = 24 * 3_600_000;

    /// A healthy sweep service silences it; otherwise it is information
    /// until no unsandboxed lap has run for over a day.
    #[test]
    fn the_sandboxed_advice_is_silent_with_a_running_service_and_loud_only_when_stale() {
        let now = 10 * DAY_MS;
        assert_eq!(sandboxed_advice_severity(Some(now), now, true), None);
        assert_eq!(sandboxed_advice_severity(None, now, true), None);
        assert!(matches!(
            sandboxed_advice_severity(Some(now - 3_600_000), now, false),
            Some(StatusAdviceSeverity::Info)
        ));
        assert!(matches!(
            sandboxed_advice_severity(None, now, false),
            Some(StatusAdviceSeverity::Info)
        ));
        assert!(matches!(
            sandboxed_advice_severity(Some(now - DAY_MS - 1), now, false),
            Some(StatusAdviceSeverity::Warning)
        ));
    }
}
