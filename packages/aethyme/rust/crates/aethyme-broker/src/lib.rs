//! Local agent broker — operational state model (Phase 1).
//!
//! This crate owns the broker's SQLite store at `<repo>/.aethyme/broker.db`:
//! sessions, leases, gates, gate results, the merge queue, and the
//! append-only event log. It is deliberately a **library first**: every
//! operation and query is a typed method on [`BrokerStore`]; the CLI (and
//! any later TUI) are thin clients and must never touch the database
//! directly.
//!
//! Design contract (see `docs/aethyme-local-agent-broker.md` at the repo
//! root):
//! - Broker state never goes into the graph schema; the graph engine's
//!   redb/fragment storage is a separate, read-only advisory concern.
//! - Sessions are identified by their worktree (attach-first): `pid` and
//!   `command` are optional metadata for spawned sessions only.
//! - The events table is append-only and carries a `schema_version` per
//!   row from day one — it is the versioned integration contract for any
//!   future surface.
//! - Many concurrent CLI *processes* coordinate through this database:
//!   WAL mode + busy_timeout, no daemon. Designed for 15 concurrent
//!   sessions, stress-tested at 20 (see `tests/stress.rs`).

mod advisories;
pub mod agent_hook;
pub mod analysis_view;
mod archive_cleanup;
mod artifact_catalog;
mod artifact_claim;
mod artifact_use_reconcile;
mod atomic_file;
pub mod attribution;
pub mod audit;
mod background_config;
pub mod base_incidents;
mod blockers;
pub mod boundaries;
mod bounded_output;
mod broker;
mod cargo_target_prune;
mod change_classification;
mod chau7_mcp;
mod chau7_tabs;
mod checkout_trash;
mod checkout_warm;
mod cleanup_audit;
mod cleanup_batch;
mod cleanup_config;
mod cleanup_resolve;
mod clock;
mod latency_attribution;
mod phase_telemetry;
pub mod service;
mod telemetry_config;
pub mod vcs;
/// The shared `.aethyme` configuration loader (#1223): `<stem>.toml`,
/// `<stem>.yaml` or `<stem>.yml`, exactly one, as one `toml::Value`.
pub mod config_source {
    pub use aethyme_config::*;
}
pub mod collaboration_archive;
pub mod collaboration_capture;
pub mod collaboration_cli;
pub mod collaboration_context;
pub mod collaboration_gc;
pub mod collaboration_identity_store;
pub mod collaboration_sensitive;
pub mod collaboration_state;
pub mod collaboration_submit;
pub mod composer;
pub mod composition;
mod disk_headroom;
mod duplicate_work;
pub mod exit_status;
pub mod mcp_config_hygiene;
mod mcp_processes;
mod memory_guard;
mod resource_pressure;
mod root_generation;
mod system_programs;
// The T03 mapping adapter is compiled for the experimental contract tests but is not activated by a provider.
#[allow(dead_code)]
pub mod experimental_symbol_mapping;
pub mod local_capture_notice;
pub mod native_gates;
pub mod resolution;
pub use disk_headroom::{
    DEFAULT_GATE_HEADROOM_BYTES, GateCacheUsage, TEST_AVAILABLE_BYTES_ENV, available_bytes,
    refusal as disk_headroom_refusal,
    refusal_with_gate_cache as disk_headroom_refusal_with_gate_cache,
};
pub mod cli;
mod cli_output;
mod console;
pub mod content_gate;
pub mod contract_check;
mod db_busy;
mod delivery;
mod enrollment_publication;
mod error;
pub mod events;
mod exposures;
mod external_events;
mod file_lock;
pub mod file_rules;
mod gate_admission;
mod gate_cache_gc;
mod gate_database;
mod git_porcelain_probe;
mod outbox;
pub use gate_database::GateBrokerDatabase;
mod gate_debris;
mod gate_log_retention;
mod gate_profile;
mod gate_row_expiry;
pub use gate_debris::{
    CONTAINER_RUNTIME_ENV, CliContainerRuntime, ContainerRuntime, DOCTOR_PLAN_SCHEMA_VERSION,
    DOCTOR_REMOVED, DebrisAction, DebrisApplyOutcome, DebrisApplyReport, DebrisItem, DebrisOwner,
    DebrisPlan, DebrisRemoval, DebrisRuntime, GATE_LABELS_ENV, GATE_RUN_ID_ENV, GateRunLabels,
    RuntimeResource, RuntimeResourceKind,
};
pub mod agent_supervisor;
mod auto_cleanup;
mod auto_update;
pub mod environments;
pub mod execution_resources;
pub mod execution_snapshot;
pub mod execution_supervisor;
pub mod execution_verifier;
mod fetch_failure;
mod foreground_io;
mod gate_doctor;
mod gates;
mod gc;
mod gh_ref_guard;
mod git;
mod git_checkout_identity;
mod git_maintenance_lock;
mod git_probe_cache;
mod git_read;
mod github_target;
mod graph_impact;
mod graph_impact_envelope;
mod graph_integrity;
mod homebrew;
pub mod hooks;
mod host_boot;
pub(crate) mod host_janitor;
mod host_operations;
mod host_state;
pub mod import_boundaries;
pub mod import_boundary_coverage;
pub mod init;
pub mod initiative;
pub(crate) mod inline_exec_supervisor;
pub mod insights;
pub mod install_health;
pub mod install_replacement;
mod intel_mac;
mod issue_form;
mod issue_set;
mod issue_set_apply;
mod issue_set_github;
pub mod knowledge_switch;
pub mod knowledge_upgrade;
mod lease_export;
mod lease_wording;
mod leases;
pub mod local_acceptance;
pub mod local_authority;
pub mod local_budget;
pub mod local_controller;
pub mod local_exchange;
pub mod local_generation;
pub mod local_handoff;
pub mod local_restore;
pub mod local_source_transport;
pub mod local_target;
pub mod local_wave;
mod main_checkout_sync;
mod main_drift;
pub mod main_graph;
pub mod managed_services;
mod merged_branches;
pub mod push_related;
pub(crate) mod resolution_change;
mod sandbox_context;
// Opt-in MCP server launching without launcher chains (`aethyme mcp`).
pub mod mcp;
mod measurement;
mod merge;
mod merge_acceptance;
mod merge_chain;
mod node_compile_cache;
mod object_store;
mod operation_stats;
mod operations;
pub mod overlap_diff;
mod overlap_pairs;
mod ownership;
mod peer_impact;
mod volume_identity;
mod worktree_registry;
pub use ownership::{
    MAX_OWNERSHIP_CLAIM_NAME_CHARS, OwnershipClaim, OwnershipClaimReport, OwnershipClaimView,
};
pub mod plugin_cli;
mod pr;
mod pr_body;
mod pr_link;
mod pr_monitoring;
mod runtime_paths;
pub use runtime_paths::broker_runtime_ignore_patterns;
mod metric_window;
mod scopes;
pub mod scoreboard;
mod submission_ownership;
mod submit_progress;
pub use submit_progress::{
    InFlightSubmit, SUBMIT_STALL_AFTER, SlotHolder, SubmitProgressRecord, WaitPosition,
};
mod waiters;
pub use waiters::{CurrentWaiter, WaitRecord};
pub mod lease_liveness;
pub mod lease_requests;
pub mod session_guidance;
pub mod session_holder;
mod task_context;
mod test_storage;
mod text_redaction;
/// Archiving of closed agent transcripts, on by default (`aethyme transcripts`).
pub mod transcripts;
mod unpushed;
pub mod worktree_location;
mod worktree_report;
mod worktree_watch;
pub use pr_monitoring::{
    activate as activate_pr_monitoring, active_sessions as pr_monitoring_sessions,
    deactivate as deactivate_pr_monitoring, is_active as pr_monitoring_is_active,
};
mod cleanup_whole_setting;
mod dead_worktree_registrations;
#[cfg(any(target_os = "macos", all(test, unix)))]
mod gc_sweep_service;
mod index_temp_files;
mod jj_index_stats;
mod jj_lock_phases;
mod jj_op_history;
mod jj_orphan_workspaces;
mod jj_registrar;
mod jj_workspace_add;
mod jj_workspace_link;
mod jj_workspace_lock;
mod outcome_issues;
mod outcome_report;
mod pack_temp_files;
mod pr_projection;
mod pr_watch;
#[cfg(unix)]
mod pr_watch_service;
#[cfg(any(target_os = "macos", all(test, unix)))]
mod pr_watch_service_install;
mod preparation;
mod primary_checkout;
pub mod proof_lane;
mod quality_report;
mod quick_test;
mod readiness;
mod recommendations;
mod reconciliation;
mod record_retention;
mod ref_backlog;
mod release_compatibility;
pub mod release_manifest;
mod remote_branch_cleanup;
mod remote_target;
mod removal;
pub mod renamed_targets;
mod repo_watch;
mod report;
mod report_filing;
mod rerere_cache;
#[cfg(unix)]
mod scheduled_service;
mod watch_tick_budget;
pub use chau7_tabs::{
    Chau7DispatchAction, Chau7Resolution, Chau7ResolutionRefusal, Chau7Tab, Chau7TabReadiness,
    dispatch_action, resolve_session_tab, workspace_tab_ids,
};
pub use pr_link::{creates_pull_request, pull_request_number_from_output};
pub use quality_report::{
    QUALITY_REPORT_COMMENT_MARKER, QUALITY_REPORT_MAX_BODY_BYTES, QUALITY_REPORT_MAX_GATES,
    QUALITY_REPORT_MAX_INPUT_BYTES, QUALITY_REPORT_SCHEMA_VERSION,
    QUALITY_REPORT_SECTION_END_MARKER, QUALITY_REPORT_SECTION_MARKER, QualityGateCache,
    QualityGateEvidence, QualityGateStatus, QualityReport, QualityReportComment,
    QualityReportError, QualityReportProvenance, QualityReportPublicationAction,
    QualityReportPublicationFacts, QualityReportPublicationPlan, QualityReportPublicationReceipt,
    QualityReportPublisher, QualityReportRoute, QualityReportScope, QualityReportSource,
    QualityReportStatus, QualityReportTotals, merge_quality_report_section, plan_quality_report,
    preserve_quality_report_section, publish_quality_report, render_quality_report,
};
mod reclaim;
mod reclaim_order;
pub use reclaim::{
    ReclaimCandidate, ReclaimOutcome, ReclaimPlan, apply as apply_reclaim,
    classify as classify_reclaim, directory_bytes, is_artefact_directory,
    is_artefact_directory_with_extras, is_within as reclaim_is_within, reclaimable_bytes,
    scan as scan_reclaim, scan_with_extra_directories as scan_reclaim_with_extra_directories,
};
pub mod representation;
pub use representation::{
    ContentVerdict, Landing, LandingEvidence, LandingOutcome, LandingSearch, LandingVerdict,
    SessionContent, content_at as representation_content_at, find_landing, landing_base,
    plan_digest as representation_plan_digest, session_content, work_landed,
};
mod abandonment_safety;
mod command_costs;
mod command_temp;
mod pr_overlap;
mod repository_contract;
mod resources;
mod retention;
mod review;
mod review_backend;
mod review_execution;
mod review_facts;
mod review_ledger;
mod review_report;
mod review_trigger;
mod rule_comments;
mod schema;
mod session_abandonment;
mod session_auto_close;
mod session_churn;
mod session_freshen;
mod session_push;
mod session_rescue;
mod session_run_files;
mod session_scratch;
mod session_stack;
mod session_sync;
mod shared_edit_advice;
mod ship;
mod stale_session_policy;
mod start_reservation;
mod status_reads;
mod storage;
pub mod storage_ledger;
mod store;
pub mod train;
mod types;
mod update;
mod update_cache;
mod verification;
mod verify_loop;
mod version;
mod worktree_freshness;
mod worktree_reconcile;
mod worktree_status_activity;

pub use aethyme_graph_storage::{
    GRAPH_CONFIG_RELPATH, GraphAuthority, GraphIntegrityPolicy, GraphIntegrityPolicyError,
};
pub use attribution::{Attribution, Identity};
pub use auto_cleanup::{
    AbandonmentRetirementView, AutoCleanupCheckTimings, AutoCleanupGateChecks, AutoCleanupLanes,
    AutoCleanupMemoHits, AutoCleanupPlan, AutoCleanupPolicy, AutoCleanupReport, AutoKeptCheckout,
    AutoRemovedCheckout, BUILT_IN_REGENERABLE, BlockedByIgnored, CapacityRemovalSlice, CheckTiming,
    LandedSessionRetirementView, SessionRetirementCursorPosition, SessionRetirementDeferredReason,
    kept_reason_code,
};
pub use blockers::{
    BLOCKER_CLEARED, Blocker, BlockerKind, BlockerRef, BlockerReport, BlockerScope,
    BlockerSourceError, PairedRecovery, UnblockOutcome, UnblockRefusal, UnblockReport,
    UnblockRequest,
};
pub use boundaries::{
    BOUNDARY_EXEMPT_TRAILER, BoundaryEvidence, BoundaryExemption, BoundaryFinding, BoundaryLevel,
    BoundaryPolicy, BoundaryStatus,
};
pub use broker::{
    AdoptBaseFreshness, AdoptBaseFreshnessRelation, AdoptCarriedOwnership, AdoptIntegrationDrift,
    AdoptIntegrationRelation, AdoptIntegrationSync, AdoptIntegrationSyncOutcome, AdoptMode,
    AdoptOptions, AdoptOutcome, AdoptReport, AgentView, Broker, BrokerOpError, BrokerOpenOptions,
    BypassedIntegration, CLEANUP_PLAN_SCHEMA_VERSION, CheckpointRecoveryAction,
    CheckpointRefusalCode, CleanupDisposition, CleanupPlan, CleanupProvenance,
    CleanupRepresentation, CleanupRetention, CleanupSweepFailure, CleanupSweepReport,
    CleanupWorktreePlan, CommitOwner, DoctorRepairStatus, DoctorReport, FinishCleanupHandoff,
    FinishCleanupReport, FinishDelivery, FinishGateCacheSource, FinishGateRun,
    FinishGraphIntegrity, FinishHandoff, FinishLease, FinishLeaseState, FinishOptions,
    FinishPendingWork, FinishReport, FinishStatus, GuardedExecReport,
    HEALTH_CHECK_ELIGIBILITY_BUDGET, IntegrationBypassReason, IntegrationLiveSession,
    IntegrationMovementNotice, LeaseBlocker, LeaseClaimReport, LeaseOverlapRelation, LeasePathPlan,
    LeasePlan, LeasePlanOverlap, MAX_OWNER_COMMITS, OwnedCommit, OwnersReport,
    OwnershipAuditReport, PromotedConflict, RecentCommandFailure, RepairAction,
    RepairGateSelection, RepairReport, RepairSource, RepresentationScan, RetentionConfigStatus,
    SESSION_NOTE_MAX_BYTES, SemanticGateAdvice, SemanticGateSelection, SemanticGateSource,
    SemanticGateSourceStatus, SemanticGateSuggestionChain, SessionCheckpointApplyReport,
    SessionCheckpointRecoveryPlan, SessionHandoffReport, SessionStartBase,
    SessionStartBaseEvidence, StartAgentReport, StartReport, StatusAdvice, StatusAdviceSeverity,
    StatusBrief, StatusIntegrationRelation, StatusSummary, StatusView, VersionRepairReport,
    VersionRepairStep, WORKTREE_ROOT_SCHEMA_VERSION, WorktreePlacement, WorktreeRootPlan,
    WorktreeRootSource,
};
pub use change_classification::{
    CHANGE_CLASSIFICATION_SCHEMA_VERSION, ChangeClassification, ChangeClassificationError,
    ChangeClassificationPolicy, ChangeInputs, ChangeSize, ChangedFile, ContractSurface,
    DEFAULT_PR_SIZE, DEFAULT_TRIVIAL, PrSizeLevel, PrSizeReport, RiskSignals, SIGNAL_NAMES,
    SizeBounds, SizeTier, classify as classify_change, linguist_generated_paths, parse_numstat_z,
    pr_size_report, summary_line as change_summary_line,
};
pub use cleanup_audit::{
    AuditDisposition, AuditItem, AuditOwner, AuditSummary, AuditTarget,
    CLEANUP_AUDIT_SCHEMA_VERSION, CheckoutState, CleanupAudit, CommittedWork,
};
pub use cleanup_batch::{
    CLEANUP_RESOLVE_BATCH_SCHEMA_VERSION, CleanupResolveBatchOutcome, CleanupResolveBatchPlan,
    CleanupResolveBatchResult, CleanupResolveBatchTarget, MAX_CLEANUP_RESOLVE_BATCH_TARGETS,
};
pub use cleanup_resolve::{
    ArchivedFile, CLEANUP_RESOLVE_SCHEMA_VERSION, CleanupResolveOutcome, CleanupResolvePlan,
    IgnoredPath, IgnoredPathClassification, RecoveryLandingAssessment, RecoveryLandingState,
};
pub use console::{
    CONSOLE_EXCLUSIVE_KEY, CONSOLE_INTEGRATION_REF, CONSOLE_MARKER_DIGEST_ENV, CONSOLE_MARKER_ENV,
    CONSOLE_MARKER_SCHEMA_VERSION, CONSOLE_NAMESPACE_KEY, CONSOLE_PORT_KEY, CONSOLE_SLOT_KEY,
    ConsoleCheckoutStatus, ConsoleConfig, ConsoleHealth, ConsoleIdentity,
    ConsoleIntegrationRelation, ConsoleMarkerRecord, ConsoleMode, ConsoleRevision,
    ConsoleRuntimeMarker, ConsoleStaleReason, DEFAULT_CONSOLE_POOL_LIMIT, DEFAULT_CONSOLE_PORT,
    DEFAULT_CONSOLE_PORT_END, DEFAULT_CONSOLE_TTL_SECONDS, classify_console, console_health,
    console_holder_replaced, console_identity, console_leases, console_marker_directory,
    console_marker_for_lease, console_port, console_request, console_request_with_options,
    console_revision, read_console_markers, remove_console_marker, worktree_fingerprint,
    write_console_marker,
};
pub use delivery::{
    DEFAULT_DELIVERY_CLAIM_SECONDS, DELIVERY_ADAPTER_PROTOCOL_VERSION,
    DELIVERY_OUTBOX_SCHEMA_VERSION, DeliveryClaimReport, DeliveryCompletion, DeliveryEnvelope,
    DeliveryError, DeliveryOutboxItem, DeliveryPolicy, DeliveryStatus, DeliverySubscription,
};
pub use duplicate_work::{
    DuplicateWork, DuplicateWorkReason, StartReuseCandidate, StartReusePlan, StartReuseRequest,
    pr_numbers_in_task,
};
pub use enrollment_publication::{EnrollmentPublication, EnrollmentPublicationRequest};
pub use error::BrokerError;
pub use exposures::{
    AdvisoryReconciliationItem, EXPOSURE_RECONCILIATION_SCHEMA_VERSION,
    ExposureReconciliationApplyReport, ExposureReconciliationPlan, ExposureRemainingItem,
};
pub use external_events::{
    EXTERNAL_EVENT_MAX_AGE_MS, EXTERNAL_EVENT_SCHEMA_VERSION, ExternalEventEnvelope,
    ExternalEventError, ExternalEventIngestReport, ExternalEventKind,
    ExternalEventOwnershipCandidate, ExternalEventProvider, ExternalEventReconcileReport,
    ExternalEventReconciliation, ExternalEventRecord, ExternalEventStatus,
    ExternalVerificationMethod, VerifiedExternalSource, external_event_digest,
};
pub use file_rules::{FileRule, FileRuleFinding, FileRuleLevel, FileRuleReport, FileRulesPolicy};
pub use gate_doctor::{
    GateDiagnostic, GateDiagnosticConfidence, GateDiagnosticId, GateDiagnosticSeverity,
    GateDoctorError, GateDoctorGate, GateDoctorReport, GateProbeMutations, GateProbeOutcome,
    GateProbeReport, GateProbeWorktree, inspect_gate_quality, probe_gate_quality,
    static_gate_diagnostics,
};
pub use gates::{
    CachePolicy, GATE_SCOPE_MANIFEST_SCHEMA_VERSION, GATES_CONFIG_RELPATH, Gate, GateConfigError,
    GateProgressSink, GateResourceProvenance, GateRunOutcome, GateScopeDefinition, GateScopeError,
    GateScopeEvaluation, GateScopeManifest, GateScopeSelection, GraphIntegrityScopeContract,
    PrePushPlan, PrePushReport, PrePushUpdate, PrePushValidationError, SemanticGateScopeContract,
    evaluate_gate_scope, evaluate_gate_scope_with_graph, gate_scope_manifest,
    gate_scope_manifest_with_graph, load_gates, load_gates_at_commit, parse_gates, plan_pre_push,
    select_gates, verify_gate_scope_manifest,
};
pub use gc::{
    ArtifactSweepBlockerExample, ArtifactSweepBlockerSummary, ArtifactSweepLane,
    ArtifactSweepLastReport, ArtifactSweepLegacyUnscopedState, ArtifactSweepOutcome,
    ArtifactSweepReport, BackgroundPriority, CheckoutTrashBacklog, GC_PLAN_SCHEMA_VERSION,
    INLINE_ARTIFACT_SWEEP_BUDGET_MS, TEST_ARTIFACT_SWEEP_DISCOVERY_ENTRIES_ENV,
    UNCLASSIFIED_ARTIFACT_REPORT_THRESHOLD_BYTES, UnattendedPacingSummary,
};
pub use git::enable_repository_identity_memory;
pub use git::{
    CherrySide, CommitShape, GitError, GitRepo, GitTimeoutDetail, GitTimeoutSource, LoggedCommit,
    MergeSimulation, RemoteDefaultBranch, UncommittedSummary,
};
pub use git_checkout_identity::CHECKOUT_IDENTITY_FROM_FILES;
pub use github_target::{
    GithubApiTargetEvidence, GithubTargetError, ResolvedGithubTarget, resolve_github_target,
};
pub use graph_impact::{
    GRAPH_IMPACT_CONTRACT_SCHEMA_VERSION, GRAPH_IMPACT_DEFAULT_BUDGET, GRAPH_IMPACT_MAX_BUDGET,
    GRAPH_IMPACT_MAX_DEPTH, GRAPH_IMPACT_MAX_NODES, GRAPH_IMPACT_RESULT_LIMIT, GraphImpactChain,
    GraphImpactChangedSymbol, GraphImpactChangedSymbolsStatus, GraphImpactConfidence,
    GraphImpactContractError, GraphImpactContractStatus, GraphImpactCoverage, GraphImpactLimits,
    GraphImpactLookup, GraphImpactMode, GraphImpactProvenance, GraphImpactProvider,
    GraphImpactQuery, GraphImpactReport, GraphImpactRepository, GraphImpactRequestSummary,
    GraphImpactRiskHints, GraphImpactSet, GraphImpactStatus, GraphStoreImpactProvider, ParsedPatch,
    diff_digest, looks_like_patch, parse_diff_text, parse_patch, revision_bound_impact_report,
    revision_bound_impact_report_for_patch,
};
pub use graph_impact_envelope::{UnbindableImpactReport, impact_analysis_envelope};
pub use graph_integrity::{
    GraphIntegrityOutcome, GraphIntegrityRejection, GraphIntegrityStatus, GraphIntegrityVerdict,
};
pub use homebrew::render_homebrew_formula;
pub use hooks::{HookReport, HookSnippet, HookState, HooksError};
pub use host_operations::{
    HostOperation, HostOperationError, HostOperationGuard, default_host_operation_db_path,
    host_operation, reconcile_host_operation,
};
pub use import_boundaries::{ImportBoundaryFinding, ImportCheckStatus};
/// The insights report's own pull request input, distinct from the review
/// trigger's provider snapshot of the same name.
pub use insights::PullRequestObservation as InsightsPullRequest;
pub use insights::{
    Coverage, DurationSummary, FoldedEvents, GateObservation, IDLE_GAP_MS, INSIGHTS_SCHEMA_VERSION,
    InsightGateRow, InsightSessionRow, InsightsInput, InsightsQuery, InsightsReport, Outcome,
    OutcomeCounts, PullRequestSummary, SessionInsightRow, SessionSummary, Stage, Window,
    fold_events, report, stage_for_event, stage_map,
};
pub use issue_form::{
    ISSUE_FORM_RENDER_SCHEMA_VERSION, ISSUE_REVIEW_ARTIFACT_SCHEMA_VERSION, IssueFormFieldKind,
    IssueFormFieldStatus, IssueFormRenderResult, IssueFormRenderedField, IssueFormWriteResult,
    render_issue_form, write_issue_form_render_atomic,
};
pub use lease_export::{
    DEFAULT_LEASE_ROUTING_EXPORT_LIMIT, LEASE_ROUTING_EXPORT_SCHEMA_VERSION,
    LeaseExportConflictState, LeaseExportPathKind, LeaseExportRepository, LeaseExportSelector,
    LeaseExportState, LeaseRoutingConfiguration, LeaseRoutingExport, LeaseRoutingExportError,
    LeaseRoutingExportOptions, LeaseRoutingItem, MAX_LEASE_ROUTING_EXPORT_LIMIT,
};
pub use leases::{LeaseIgnoreRules, Overlap, detect_overlaps};
pub use main_checkout_sync::{MainCheckoutStatus, SyncReason};
pub use main_drift::DefaultBranchDrift;
pub use measurement::{
    BudgetVerdict, MeasuredTotal, SizeRecord, SizeRecords, SizeScan, budget_verdict,
};
pub use merge::{
    ACTION_REQUIRED_RELPATH, BatchMember, PromoteConfig, QueuedBatchReceipt,
    SubmissionCommitOwnership, SubmissionCommitProvenance, SubmissionConflict,
    SubmissionGateVerification, SubmissionGateVerificationStatus, SubmissionIntegrationState,
    SubmissionPlan, SubmitOutcome, VERIFIED_AGAINST_INTEGRATION, VERIFIED_AGAINST_LOCAL_DEFAULT,
    VERIFIED_AGAINST_UPSTREAM, VerificationBase,
};
pub use operation_stats::{
    DEFAULT_OPERATION_STATS_LIMIT, HooksOutsideLockStats, MAX_OPERATION_STATS_LIMIT,
    OPERATION_STATS_SCHEMA_VERSION, OperationKindStats, OperationQueueDepthStats, OperationStats,
    OperationTimingDistribution, RefDeterminationStats, UnrelatedContentionStats,
};
pub use operations::{
    CoordinatedCommand, CoordinatedOperationReport, OperationReconcileReport, PushedRef,
};
pub(crate) use operations::{
    MissingOperationFlags, is_within, missing_operation_flags, worktree_relative_push_sources,
};
pub use operations::{
    OperationReconciliation, OperationReconciliationRecovery, OperationReconciliationState,
    OperationShowReport, OutcomeConflict, PendingOutcomeRecord, PostMergeCleanupReport,
    PostMergeCleanupState, QueueWait, UnknownOutcomeRecovery, classify_gh, classify_git,
};
pub use outcome_issues::{
    AUTOMATION_ISSUES_POLICY_KEY, AutomationIssuesPolicy, IssueRef, OUTCOME_ISSUE_SCHEMA,
    OutcomeIssueAction, OutcomeIssueError, OutcomeIssueGh, OutcomeIssueRefusal,
    OutcomeIssueRequest, OutcomeIssueResult, OutcomeRule, SystemGh, outcome_marker,
    recent_outcome_issue_refusals, upsert_outcome_issue, upsert_outcome_issue_for_repository,
    valid_outcome_source,
};
pub use outcome_report::{
    OUTCOME_REPORT_SCHEMA, OutcomeActionRecord, OutcomeIssueSink, OutcomeReport,
    OutcomeReportError, OutcomeReportRequest, RepositoryIssueSink, outcome_fingerprint,
    outcome_note_sender, report_outcome,
};
pub use overlap_pairs::{
    BUDGET_EXHAUSTED_REASON, OverlapPair, OverlapSeverity, overlap_state_reads,
};
pub use pr::{
    PrActivityItem, PrCheckOptions, PrCheckReport, PrCheckRun, PrDecision, PrDecisionStatus,
    PrDispatchReport, PrDispatchStatus, PrError, PrMarker, PrSummary,
};
pub(crate) use pr_overlap::PlannedPathPrOverlapCheck;
pub use pr_overlap::{
    PrOverlap, PrOverlapCheck, PrOverlapLineDetails, PrOverlapLineRange, PrOverlapPathRanges,
    PrOverlapRangeBasis,
};
pub use pr_projection::{
    COMMENT_MARKER, OwnedComment, PR_PROJECTION_SCHEMA_VERSION, PrProjectionAction,
    PrProjectionError, PrProjectionFacts, PrProjectionPolicy, ProjectedReview,
    ProjectedReviewState, ReviewProjection, find_owned_comment, project, render_comment,
    rest_comment_id,
};
pub use pr_watch::{
    DEFAULT_PR_SCHEDULER_LIMIT, DEFAULT_PR_WATCH_INTERVAL_SECONDS,
    GithubCliPullRequestWatchProvider, MAX_PR_SCHEDULER_LIMIT, NewPullRequestWatch,
    PULL_REQUEST_SCHEDULER_SCHEMA_VERSION, PULL_REQUEST_WATCH_SCHEMA_VERSION, PullRequestActivity,
    PullRequestActivityBatch, PullRequestActivityKind, PullRequestActivityMetadata,
    PullRequestBatchAckOutcome, PullRequestBatchStatus, PullRequestSchedulerDisposition,
    PullRequestSchedulerTickReport, PullRequestSchedulerWatchResult, PullRequestSnapshot,
    PullRequestWatch, PullRequestWatchError, PullRequestWatchPollReport, PullRequestWatchProvider,
    PullRequestWatchRequest, PullRequestWatchStatus,
};
pub use preparation::PreparationCacheWaitingOn;
pub use preparation::cache_activity::{
    PreparationCacheActivity, PreparationCacheOperation, PreparationCacheOperationSummary,
};
pub use preparation::cache_measurement::{
    MeasurementInterruptionReason, MeasurementOutcome, SharedCacheBackgroundMeasurementReport,
    SharedCacheMeasurement, SharedCacheMeasurementInterruption, SharedCacheMeasurementRequest,
    SharedCacheMeasurementStatus, SharedCacheMeasurementUse,
};
pub use preparation::recovery_state::{RotationRecoveryRecord, RotationRecoveryState};
pub use preparation::{
    PREPARATION_CONFIG_RELPATH, PREPARATION_REPORT_SCHEMA_VERSION, PREPARATION_SCHEMA_VERSION,
    PreparationCachePolicy, PreparationConfig, PreparationError, PreparationReport,
    PreparationState, PreparationStatus, PreparationStep, PreparationStepResult, RuntimeProbe,
    SharedCacheRotation, SharedCacheRotationReason,
};
pub use quick_test::{
    Chau7Probe, QuickTestError, QuickTestGateOutcome, QuickTestGateReport, QuickTestMode,
    QuickTestOptions, QuickTestReport, QuickTestStep, run_broker_quick_test,
    run_broker_quick_test_with_options,
};
pub use readiness::{
    READINESS_SCHEMA_VERSION, ReadinessAction, ReadinessDimension, ReadinessDimensionId,
    ReadinessEvidence, ReadinessFinding, ReadinessReport, ReadinessState, RepositoryOperatingMode,
    RepositoryReadinessMode, inspect_repository_readiness, render_readiness_json,
    render_readiness_text,
};
pub use reclaim_order::{
    ReclaimOrder, ReclaimRanking, clears_budget, deficit_bytes, order_for as reclaim_order_for,
    over_budget,
};
pub use recommendations::{
    MaintainerRecommendation, RECOMMENDATION_DURATION_MIN_SAMPLES,
    RECOMMENDATION_GATE_HISTORY_LIMIT, RECOMMENDATION_HISTORY_LIMIT, RECOMMENDATION_MIN_SAMPLES,
    RECOMMENDATION_SCHEMA_VERSION, RECOMMENDATION_SLOW_MEDIAN_MS, RECOMMENDATION_SLOW_P95_MS,
    RecommendationConfidence, RecommendationKind, derive_conflict_recommendations,
    derive_gate_recommendations, derive_isolation_resource_recommendations,
};
pub use reconciliation::{
    AutomaticIntegrationCleanupReport, AutomaticIntegrationCleanupState,
    IntegrationDriftAssessment, IntegrationDriftEntry, IntegrationDriftEntryState,
    IntegrationReconcileClassification, IntegrationReconcileCommit,
    IntegrationReconcileCommitOrigin, IntegrationReconcileEntry, IntegrationReconcileEquivalence,
    IntegrationReconcileOptions, IntegrationReconcilePlan,
    IntegrationReconcileRecordedResolutionEvidence, IntegrationReconcileRecordedResolutionTemplate,
    IntegrationReconcileReport, IntegrationReconcileResolutionAudit,
    IntegrationReconcileResolutionContract, IntegrationReconcileResolutionTemplate,
    IntegrationReconcileResolutionTemplateDocument, IntegrationReconcileUnrecordedDisposition,
    IntegrationReconcileUnrecordedDispositionRule, IntegrationReconcileUnrecordedResolutionAudit,
    IntegrationReconcileUnrecordedResolutionEvidence,
    IntegrationReconcileUnrecordedResolutionTemplate, IntegrationRefresh,
    IntegrationRefreshTrigger,
};
pub use release_compatibility::{
    BROKER_STORAGE_CURRENT_SCHEMA, BROKER_STORAGE_MINIMUM_SCHEMA, ENGINE_PROTOCOL_VERSION,
    MINIMUM_GIT_VERSION, REPOSITORY_SCHEMA_VERSION,
};
pub use release_manifest::{
    DETACHED_RELEASE_TARGETS, RELEASE_MANIFEST_SCHEMA_VERSION, RELEASE_TARGETS,
    REQUIRED_RELEASE_BINARIES, ReleaseArtifact, ReleaseBrokerStorageCompatibility,
    ReleaseCompatibility, ReleaseInstaller, ReleaseManifest, WINDOWS_RELEASE_TARGET,
    release_archive_filename,
};
pub use remote_target::{
    RemoteAssertionEvidence, RemoteCommandSelectionEvidence, RemoteIdentityEvidence,
    RemoteResolutionEvidence, RemoteTargetError, RemoteUrlEvidence, RemoteUrlSource,
    RemoteUrlSyntax, ResolvedRemoteTarget, resolve_remote_command_target, resolve_remote_target,
};
pub use renamed_targets::RenamedTarget;
pub use repo_watch::{
    DEFAULT_REVIEW_PROMPT, GithubCliRepositoryWatchProvider, REPOSITORY_DELIVERY_ID_BASE,
    REPOSITORY_WATCH_LIST_LIMIT, REPOSITORY_WATCH_SCHEMA_VERSION, REVIEW_PROMPT_VARIABLES,
    RepositoryDeliveryEnvelope, RepositoryDeliveryItem, RepositoryDeliveryPolicy,
    RepositoryDeliverySubscription, RepositoryEventKind, RepositoryPullRequest, RepositoryWatch,
    RepositoryWatchEvent, RepositoryWatchOptions, RepositoryWatchPollResult,
    RepositoryWatchProvider, RepositoryWatchStatus, RepositoryWatchTickReport,
    is_repository_delivery_id, load_review_prompt_template, render_repository_prompt,
    review_prompt_variables,
};
pub use report::{
    InvalidReportEntry, PreparedReport, REPORT_DOCUMENT_SCHEMA_VERSION, REPORT_FILINGS_FILENAME,
    REPORT_FILINGS_SCHEMA_VERSION, REPORT_INVENTORY_SCHEMA_VERSION, REPORT_MAX_BYTES,
    REPORT_RECENT_EVENT_LIMIT, REPORT_RECENT_GATE_LIMIT, REPORT_RECENT_OPERATION_LIMIT,
    REPORT_SNAPSHOT_SCHEMA_VERSION, ReportBuild, ReportCaptureError, ReportCaptureResult,
    ReportDocument, ReportEventType, ReportFilingState, ReportGateCacheSource,
    ReportGateObservation, ReportGateProvenance, ReportGraphIntegrity, ReportInspection,
    ReportKind, ReportLastFailure, ReportList, ReportOperation, ReportPlatform, ReportSession,
    ReportSnapshot, ReportSnapshotBuilder, ReportSummary, list_reports, prepare_report,
    show_report, write_report_atomic,
};
pub use report_filing::{
    REPORT_FILE_SCHEMA_VERSION, ReportFileError, ReportFileResult, ReportFileState,
    file_reviewed_report,
};
pub use repository_contract::{
    CANONICAL_REPOSITORY_MARKER_PATH, LOCAL_REPOSITORY_MARKER_PATH, RepositoryContract,
    RepositoryDeploymentMode, detect_repository_mode, repository_managed_paths,
    repository_state_digest,
};
pub use resources::{
    HOST_RESOURCE_REQUEST_SCHEMA_VERSION, HOST_RESOURCE_SCHEMA_VERSION, HostLeaseState,
    HostResourceAllocation, HostResourceBlocker, HostResourceConflict, HostResourceCoordinator,
    HostResourceError, HostResourceExplanation, HostResourceGrant, HostResourceHolder,
    HostResourceKind, HostResourceLease, HostResourceNotReapedLease, HostResourceNotReapedReason,
    HostResourcePlan, HostResourceQueueHolder, HostResourceQueueReport, HostResourceQueueStanding,
    HostResourceReapLease, HostResourceReapPreview, HostResourceReapReport,
    HostResourceReapReportWithDiagnostics, HostResourceRequest, HostResourceRequirement,
    HostResourceRunError, HostResourceRunReport, HostResourceWaitAdvice, HostResourceWaitStats,
    HostResourceWaiter, HostResourceWaiterDemand, default_host_resource_db_path,
    resource_environment_key, validate_host_resource_requirements,
};
pub use retention::{
    BROKER_CONFIG_RELPATH, GcApplyReport, GcArtifactCandidate, GcBlocker, GcBlockerSummary,
    GcCheckpointPinRelease, GcDeclinedArtifact, GcEnvironmentCacheCandidate,
    GcEnvironmentCacheInventory, GcFileAction, GcFileCandidate, GcGateCacheCandidate,
    GcGateCacheDisposition, GcGateCacheEntry, GcGateCacheInventory, GcHealth, GcOrphanCandidate,
    GcPlan, GcPublicationExposureExpiry, GcRecoveryArchiveCandidate, GcRowCandidate, GcRowKind,
    GcSkippedFile, GcWorktreeBlockerSummary, GcWorktreeCandidate, RETENTION_POLICY_SCHEMA_VERSION,
    RecoveryArchiveInventory, RetentionConfigError, RetentionConfigWarning, RetentionPolicy,
    RetentionPolicyLoadReport, load_retention_policy, load_retention_policy_report,
};
pub use review::{
    REVIEW_POLICY_SCHEMA_VERSION, ReviewEvidenceAdapter, ReviewLifecycle,
    ReviewLifecycleAbandonReport, ReviewLifecycleReport, ReviewLifecycleState, ReviewPolicy,
    ReviewProvider, ReviewProviderSnapshot, ReviewSatisfactionEvidence, ValidationUnlockAdapter,
    load_review_provider_snapshot,
};
pub use review_backend::{
    InFlightReview, REVIEW_ROUTING_SCHEMA_VERSION, ReviewBackend, ReviewDispatchAction,
    ReviewFallback, ReviewRoute, ReviewRoutingError, ReviewRoutingPolicy, dispatch_review,
    finished_workspaces, review_prompt,
};
pub use review_execution::{
    Chau7Handoff, Chau7Teardown, DeferredReview, GhCall, LedgerWrite, ReviewExecutionPlan,
    plan_execution,
};
pub use review_facts::{
    ProviderPullRequest, PullRequestObservation, derive_trigger, first_time_contributor,
};
pub use review_ledger::{
    ExpiredReview, RefusalClass, ReviewRefusal, ReviewRequest, ReviewRequestState, ReviewVerdict,
    ReviewWaiver, ReviewerIdentity, expired, in_flight, last_refusal, spend_by_type, waiver_for,
};
pub use review_report::{
    REVIEW_REPORTING_SCHEMA_VERSION, ReviewReportingError, ReviewReportingPolicy, ReviewSeverity,
};
pub use review_trigger::{
    AUTO_WAIVE_GUARDED_SIGNALS, ChangeFacts, ClassificationConflict, CommitClassification,
    EligibleReview, PlannedWaiver, REVIEW_TRIGGER_SCHEMA_VERSION, RefusedWaiver, ReviewFreshness,
    ReviewSchedule, ReviewSpend, ReviewTrigger, ReviewTriggerDecision, ReviewTriggerError,
    ReviewTriggerPolicy, ReviewTriggerRule, RuleActions, RuleLabel, classification_conflicts,
    decide, eligible_types, parse_classification, rule_actions, schedule,
};
pub use rule_comments::{
    CommentTemplate, OnUnmatch, PlannedComment, RULE_COMMENT_VARIABLES, RetiredComment,
    RuleComment, RuleCommentAction, RuleCommentContext, RuleCommentDecision, RuleCommentPlan,
    RuleCommentWants, UndecidedComment, own_rule_comments, plan_rule_comments, render_rule_comment,
    rule_comment_wants,
};
pub use schema::{
    COLLABORATION_FENCE_SCHEMA, CollaborationFence, EVENTS_SCHEMA_VERSION, SCHEMA_VERSION,
};
pub use scopes::{
    ScopeConflictSeverity, ScopeOverlap, classify as classify_scope_pair, detect_scope_overlaps,
    parse_scope_argument,
};
pub use session_abandonment::{
    AbandonmentDecision, AbandonmentVerdict, SessionActivity, abandoned as abandoned_sessions,
    decide as decide_abandonment, survey as survey_abandonment,
};
pub use session_churn::{ChurnDay, SessionChurnView};
pub use session_freshen::{FreshenOutcome, FreshenReport};
pub use session_push::{
    SESSION_PUSH_POLICY_KEY, SessionPullRequest, SessionPushPlan, SessionPushReport,
    SessionPushState, UncommittedCounts,
};
pub use session_scratch::SESSION_SCRATCH_ENV;
pub use session_sync::{SessionSyncReport, SyncOutcome, SyncStrategy};
pub use ship::{
    PUBLICATION_POLICY_SCHEMA_VERSION, REPOSITORY_DELIVERY_POLICY_SCHEMA_VERSION,
    RepositoryDeliveryConfig, ShipPublicationMode, ShipPublicationPolicy,
};
pub use storage::{
    STORAGE_ATTRIBUTION_SCHEMA_VERSION, STORAGE_PLAN_SCHEMA_VERSION,
    STORAGE_RECONCILIATION_SCHEMA_VERSION, StorageAppliedItem, StorageApplyFailure,
    StorageApplyReport, StorageAttribution, StorageAttributionReport, StorageCandidate,
    StorageCandidateKind, StorageDirectoryKind, StorageEntry, StorageError, StorageFilesystemKind,
    StorageGitEntry, StorageMarkerStatus, StoragePlan, StoragePrimaryArtifact,
    StoragePrimaryCandidate, StoragePrimaryCheckout, StorageReconciliation,
    StorageRecoveryArchiveGroup, StorageRoot, StorageSource, StorageSummary, storage_apply,
    storage_attribute, storage_plan,
};
pub use store::BrokerStore;
pub use types::{
    Advisory, AdvisoryAction, AdvisoryAudience, AdvisoryDeliveryMetric, AdvisoryDeliverySummary,
    AdvisoryDeliverySurface, AdvisoryEvidence, AdvisoryList, AdvisoryProducer,
    AdvisoryResolutionState, AdvisorySeverity, AutomationNote, AutomationNoteSend,
    CoordinatedOperation, DEFAULT_OPERATION_HISTORY_LIMIT, EntryExposureResolutionKind,
    EntryExposureState, EntryPathExposure, Event, GateCacheProvenance, GateDef, GateEnvironment,
    GateFailureClass, GateResult, GateStatus, Lease, LeaseKind, MAX_OPERATION_HISTORY_LIMIT,
    MAX_SESSION_SHORT_NAME_CHARS, MERGE_QUEUE_HISTORY_SCHEMA_VERSION, MergeQueueEntry,
    MergeQueueHistoryPage, MergeQueueStatusCount, MergeStatus, NewAdvisory,
    NewCoordinatedOperation, NewGateResult, NewPrWatchState, NewSession, OperationEffect,
    OperationHistoryPage, OperationHistoryQuery, OperationIdentityProvenance, OperationProvider,
    OperationStatus, PrWatchState, ScopeKind, ScopeOperation, ScopeSource, Session,
    SessionCleanupState, SessionContext, SessionNote, SessionNoteList, SessionOrigin, SessionScope,
    SessionStatus, derive_session_short_name, validate_session_short_name,
};
pub use unpushed::{UnpublishedIntegrationWork, UnpushedSessionWork, UnpushedWorkReport};
pub use update::{
    INSTALL_RECEIPT_FILENAME, INSTALL_RECEIPT_SCHEMA_VERSION, InstallReceipt, InstallationMethod,
    InstallationProvenance, ManagedRuntimeLaunch, SignatureMode, UPDATE_PLAN_SCHEMA_VERSION,
    UpdateAction, UpdateArchive, UpdateChannel, UpdateError, UpdateExecutionReport, UpdatePlan,
    bootstrap_install, build_update_plan, current_release_target, detect_installation,
    execute_confirmed_update, execute_confirmed_update_with, pin_runtime_pair_for_build,
    release_target_for, run_update_cli, sha256_bytes,
};
pub use verify_loop::{
    VerifyLoopCommandReport, VerifyLoopReport, VerifyLoopStep, VerifyLoopStepStatus,
};
pub use version::{
    BinaryBuild, VersionDriftReport, VersionDriftStatus, current_binary_build, inspect_version,
};
pub use worktree_reconcile::{
    DirectoryClaim, ObservedDirectory, ReconciledDirectory, UnclaimedDirectory,
    WORKTREE_RECONCILIATION_SCHEMA_VERSION, WorktreeReconciliation,
    reconcile as reconcile_worktree_directories, summarise as summarise_worktree_reconciliation,
};
pub use worktree_report::{
    GitWorktreeState, SizeSource, WORKTREE_REPORT_SIZE_BUDGET, WorkState, WorktreeReport,
    WorktreeRow, WorktreeSizing, build as build_worktree_report,
    build_with as build_worktree_report_with,
};

/// Repo-relative location of the broker database.
pub const BROKER_DB_RELPATH: &str = ".aethyme/broker.db";

/// Absolute path that overrides where a repository's broker database lives.
///
/// Broker state is per-repository, and `main_root()` resolves it from the git
/// common directory -- which for a worktree is the *main* checkout. That is
/// deliberate for the product and hostile to a test: a test binary's working
/// directory is its crate directory inside a real checkout, so a CLI it spawns
/// resolved the developer's live database and migrated it (#163). A branch that
/// added a migration therefore bricked every installed binary on the machine the
/// moment its tests ran.
///
/// A harness sets this to a file it owns. Unset -- the only state a shipped
/// binary ever runs in -- resolution is exactly what it was.
pub const BROKER_DB_ENV: &str = "AETHYME_BROKER_DB";

/// Report a state write that failed where stopping would be worse than going on.
///
/// For writes that follow an effect that already happened (a promotion, a
/// committed transaction), or that run on a path already returning the real
/// error. Propagating there would report failure for work that succeeded, or
/// hide the original error; dropping the result would lose the fact that broker
/// state is now incomplete. stderr is the broker's channel for non-fatal
/// diagnostics, and `warning:` is the prefix the CLI already uses for them.
pub(crate) fn warn_unrecorded<T, E: std::fmt::Display>(what: &str, result: Result<T, E>) {
    if let Err(error) = result {
        eprintln!("warning: aethyme could not {what}: {error}");
    }
}

/// Where a repository's broker database lives, honouring [`BROKER_DB_ENV`].
///
/// The override is used verbatim, so a relative value resolves against the
/// process working directory. Deliberate: an env var that silently rewrote the
/// path it was given would be one more place a caller cannot predict what it
/// opened, which is the whole complaint behind #163.
/// Gate runners additionally bind their override to canonical repository roots;
/// independent fixture repositories then retain their own storage. An explicit
/// different override still wins, and older children retain the legacy pin.
///
/// Inside a gate this refuses rather than resolve a protected repository's
/// shared database (#361); see [`gate_database::resolve`].
pub fn broker_db_path(repo_root: &std::path::Path) -> Result<std::path::PathBuf, BrokerError> {
    gate_database::resolve(
        repo_root,
        std::env::var_os(BROKER_DB_ENV).as_deref(),
        std::env::var_os(gate_database::SCOPE_ENV).as_deref(),
    )
    .map_err(BrokerError::GateDatabaseRefused)
}

/// The resolution itself, with the environment passed in.
///
/// Split out so it is testable: mutating a process-wide environment variable
/// from a test races every other test in the binary, and a resolution rule
/// this load-bearing should not go untested for that reason.
#[cfg(test)]
fn broker_db_path_with(
    repo_root: &std::path::Path,
    override_value: Option<std::ffi::OsString>,
) -> std::path::PathBuf {
    gate_database::resolve(repo_root, override_value.as_deref(), None)
        .expect("resolution without a gate scope never refuses")
}

/// Repo-relative generated projection of outstanding advisory rows.
pub const BROKER_ADVISORY_RELPATH: &str = ".aethyme/broker-advisory.md";

#[cfg(test)]
mod broker_db_path_tests {
    use super::*;
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    #[test]
    fn without_an_override_the_database_stays_under_the_repository() {
        assert_eq!(
            broker_db_path_with(Path::new("/repo"), None),
            PathBuf::from("/repo/.aethyme/broker.db")
        );
    }

    #[test]
    fn an_override_replaces_the_path_rather_than_relocating_the_repository() {
        // Verbatim: the override names the file, not a root to join
        // `.aethyme/broker.db` onto. A harness that pointed at a temp *file*
        // and got a temp *directory* back would silently write next door.
        assert_eq!(
            broker_db_path_with(Path::new("/repo"), Some(OsString::from("/tmp/t/pinned.db"))),
            PathBuf::from("/tmp/t/pinned.db")
        );
    }

    #[test]
    fn an_empty_override_is_the_same_as_no_override() {
        assert_eq!(
            broker_db_path_with(Path::new("/repo"), Some(OsString::new())),
            PathBuf::from("/repo/.aethyme/broker.db")
        );
    }
}

#[cfg(test)]
mod local_compatibility;
