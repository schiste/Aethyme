//! Deterministic removal of disposable session checkouts (#588).
//!
//! The unattended sweep already reclaims build caches. This removes the
//! checkout itself, without an operator confirming a plan, but only when four
//! proofs hold, each re-checked under the GC lock immediately before the
//! directory goes:
//!
//! 1. **Sessions.** Every broker session that names the worktree is closed.
//!    A session still open in any state -- active, idle, stale, exited --
//!    keeps it.
//! 2. **No use.** No process has a file or working directory open in it, no
//!    lease that still holds covers it (a lease whose holder is gone past its
//!    grace does not hold, one of unknown liveness does), and no gate runs.
//! 3. **Clean.** No tracked, staged or untracked change, no stash made on the
//!    branch, no rebase, merge, cherry-pick, revert or bisect in progress, and
//!    no protected ignored content. Only recognized or configured build-output
//!    directories are disposable; strict mode requires no ignored residue.
//! 4. **Contained.** Every commit is in the *fetched remote* default branch,
//!    by ancestry or by the verbatim content/patch proof. A commit that only
//!    reached local integration or a local branch is not contained.
//!
//! Anything that cannot be decided -- a listing that failed, a proof the
//! budget cut, a missing remote -- keeps the checkout and says why. Removal
//! never rests on the absence of evidence. Removal deletes the worktree and
//! its session branch and records `broker.cleanup.auto_removed` with the
//! proof; there is nothing to restore, because by proof the commits are on the
//! remote.

use crate::types::{Session, SessionCleanupState, SessionOrigin};
use crate::{Broker, BrokerOpError, GitRepo};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use blocked_by_ignored::{blocked_by_ignored_from_memo, toml_string};
use built_in_rules::{BUILD_MANIFESTS, GLOB_PROBES};
use checkout_outcomes::outermost_blockers;
use checkout_usage::{
    CAPACITY_PROBE_MIN_BUDGET, CHECKOUT_USAGE_MAX_AGE_MS, CHECKOUT_USAGE_REUSE_MS,
    RecordedCheckoutUsage, RemovalAttempt, removal_attempt_key, usage_under_pressure,
};
// Hooks through which tests steer a pass; the parts they steer read them here.
#[cfg(test)]
use cohort_scan_limits::{
    AFTER_REMOVAL_COHORT_HOOK, GIT_REMOVAL_FAILS_PART_WAY, PUT_OFF_CURSOR_RACE,
    RETIREMENT_EXHAUSTS_ITS_SHARE, SELECTION_EXHAUSTS_ITS_SHARE,
};
use cohort_scan_limits::{cleanup_cohort_page_cap, cleanup_cohort_scan_page_size};
use cohort_types::{AutoCleanupCheckoutGroup, ClosedArtifactSessionSnapshot};
use counting_scan::CountingRecordScan;
use cursors::{
    AutoCleanupCursor, SessionRetirementCursor, decode_auto_cleanup_cursor,
    decode_session_retirement_cursor,
};
use empty_directory_checks::EMPTY_IGNORED_DIRECTORY_ENTRY_LIMIT;
use fast_judging::{CheckKind, timed};
use gate_witness_verdict::GateWitnessSnapshot;
use generated_file_checks::{enclosing_regenerable, unmodified_generated_artifact};
use generated_layout_checks::{
    hypothesis_database, playwright_html_report, playwright_output_directory,
};
use git_removal_time::note_git_removal_time;
use historical_instance_checks::{
    AutoCleanupGroupInspection, AutoCleanupGroupScan, proves_removed_historical_instance,
};
use ignored_blocker_checks::ensure_ignored_content_before;
use ignored_classification_verdict::{IgnoredEntryRule, classify_ignored_entry, ignored_verdict};
use ignored_status_checks::ignored_reason_from_status;
use interrupted_removal_checks::{TrackedDeletions, interrupted_removal_in};
use keep_memo::{
    BLOCKED_BY_IGNORED_LIMIT, KeepMemo, KeepMemoEntry, checkout_head, decode_keep_memo,
    keep_memo_policy, read_small_regular_file,
};
use keep_memo_fingerprint::keep_memo_fingerprint;
use landed_memo_types::{
    DeclineMemoKey, LANDED_DECLINE_MEMO_KEY, LANDED_DECLINE_MEMO_MAX_ENTRIES,
    LIKELY_LANDED_CURSOR_KEY, LIKELY_LANDED_PASS_LIMIT, LandedDeclineMemo, SESSION_LANE_REST_KEY,
    SESSION_LANE_REST_MS, SessionLaneRest,
};
use lane_telemetry::{duration_ms, record_lane_telemetry};
use lap_order::checkout_group_cursor_session_id;
use live_overlap_checks::{first_live_worktree_overlap, now_ms};
use live_path_resolution::retirement_refs_with_deadline;
use live_paths::{ABANDONMENT_RESERVE_DIVISOR, checkout_git_dir_checked, deadline_expired};
use operation_config::MAX_ABANDONED_OPERATION_AFTER_HOURS;
use pass_limits::{
    AUTO_CLEANUP_CURSOR_KEY, AUTO_CLEANUP_CURSOR_VERSION, AUTO_CLEANUP_MAX_SELECTED_PER_PASS,
    AUTO_RECONCILE_MAX_CHECKOUTS_PER_PASS, CLEANUP_COHORT_SCAN_PAGE_SIZE,
    CLEANUP_COHORT_SCAN_ROWS_PER_SECOND, CLEANUP_COHORT_UNBOUNDED_PAGE_CAP,
    IGNORED_PATH_LISTING_BUDGET,
};
use path_absent_checks::ensure_auto_cleanup_path_absent;
use policy_globs::{file_glob_set, validate_regenerable_glob};
use priority_keep::{PriorityMemoEntry, StablePriorityKeep};
use priority_memo::{PriorityMemo, PriorityOutcome};
use proof_git_command::{
    ProofListing, proof_git_budget, proof_git_command, proof_git_output_limit,
};
use proof_git_run::{git, run_proof_git};
use proof_git_seam::{PROOF_GIT_OUTPUT_LIMIT, PROOF_IGNORED_ENTRY_LIMIT, PROOF_IGNORED_PATH_BYTES};
#[cfg(test)]
use proof_git_seam::{
    PROOF_GIT_OUTPUT_LIMIT_FOR_TEST, PROOF_GIT_PROGRAM_FOR_TEST, proof_git_seam_active,
};
use protected_name_checks::{PROTECTED_NAME_REASON, protected_ignored_path, regenerable_dir};
use registration_checks::{
    registration_head, registration_names_checkout, resolve_branch_ref_in_common,
};
use removal_estimates::{REMOVAL_SELECTION_SHARE, lane_deadline, retirement_share};
use report::deadline_expired_at;
use reproof_lanes::ClosedCohortPurpose;
use reproof_verdict::{
    CHECKOUT_DIRECTORY_MISSING, OWNERSHIP_ADOPTED_ONLY, OWNERSHIP_WITNESS_LEGACY,
    OWNERSHIP_WITNESS_NEVER_RECORDED, REPROOF_NOTHING_TO_REPROVE,
};
use retirement_limits::{
    LANDED_BUDGET_BACKOFF_BASE_MS, LANDED_BUDGET_BACKOFF_KEY, LANDED_BUDGET_BACKOFF_MAX_ENTRIES,
    LANDED_BUDGET_BACKOFF_MAX_MS, LANDED_SEARCH_HOLD_LIMIT, SESSION_RETIREMENT_BUDGET_HOLD_KEY,
    SESSION_RETIREMENT_CURSOR_KEY, SESSION_RETIREMENT_CURSOR_VERSION,
    SESSION_RETIREMENT_NOT_DUE_KEY, SESSION_RETIREMENT_NOT_DUE_MAX, SESSION_RETIREMENT_PAGE_SIZE,
};
use retirement_records::merged_pull_request_lane;
use retirement_summary::SessionRetirementSummary;
use selection_limits::{
    IGNORED_BLOCKER_LIMIT, KEEP_MEMO_MAX_AGE_MS, KEEP_MEMO_MAX_ENTRIES, KEEP_MEMO_VERSION,
    PRIORITY_CANDIDATE_LIMIT, PRIORITY_DEFER_MS, PRIORITY_GROUPS_PER_PASS,
    PRIORITY_MEMO_MAX_ENTRIES, PRIORITY_QUEUE_LIMIT, PRIORITY_REJUDGE_MS,
};
use status_records::{first_counting_record, status_record_counts, status_records};
use summary_fields::{is_zero_count, is_zero_ms};
use tagged_cache_checks::{
    protected_cache_entry, subtree_free_of_protected_entries,
    tagged_cache_without_protected_entries,
};
use unclean_checks::{UnknownIgnoredDirectories, first_change_reason};
use uncommitted_verdict::{in_progress_or_stash_reason, uncommitted_verdict};
use venv_marker_config::tip_venv_markers;
use verdict_inputs::{AutoCleanupVerdictOptions, LeaseProcessTableSnapshot};

pub(crate) use blocked_by_ignored::{
    blocked_by_ignored_from_meta, checkout_capacity_refusal_detail,
};
pub(crate) use capacity_slice::CAPACITY_REMOVAL_SLICE_KEY;
pub(crate) use checkout_usage::CHECKOUT_USAGE_KEY;
pub(crate) use cohort_accessors::ClosedArtifactCheckoutCohortResolution;
#[cfg(test)]
pub(crate) use cohort_scan_limits::LAP_LANDED_PROOF_EXHAUSTS_BUDGET;
pub(crate) use cohort_types::{
    AutoCleanupCandidate, ClosedArtifactCheckoutCohort,
    ClosedArtifactCheckoutCohortUnavailableReason,
};
pub(crate) use containment_checks::containment;
pub(crate) use cursors::AutoCleanupProgressMarker;
pub(crate) use disposable_prefixes::disposable_ignored_directory_prefixes;
pub(crate) use empty_directory_checks::{
    EmptyDirectoryWalkBudget, ignored_directory_holds_no_files,
};
pub(crate) use gate_check_counts::{
    GATE_RUNNING_OWN_SESSION, GATE_RUNNING_PATH, GATE_RUNNING_UNKNOWN_OWNER, gate_keep_kind,
};
pub(crate) use git_removal_time::take_git_removal_time;
pub(crate) use idle_strip_config::{
    IDLE_STRIP_CONFIG_KEY, idle_strip_after_ms, parse_idle_strip_after_hours,
};
pub(crate) use ignored_blocker_checks::{ignored_content_blockers, ignored_content_reason};
pub(crate) use ignored_classification_verdict::{
    RecoveryIgnoredClassification, classify_ignored, classify_ignored_for_recovery,
};
pub(crate) use interrupted_removal_checks::{
    interrupted_removal_deletions, unclean_reason_resuming_interrupted_removal, uncommitted_reason,
};
pub(crate) use keep_memo_fingerprint::head_from_checkout_files;
pub(crate) use landed_memo_types::{ListedHead, head_from_worktree_listing};
pub(crate) use live_overlap_checks::{live_worktree_overlap, overlap_resolution_error};
pub(crate) use live_path_resolution::resolve_live_worktree_paths;
pub(crate) use live_paths::{
    ContainmentProof, LiveOverlapEvidence, NotRemoved, ResolvedWorktreePath,
};
pub(crate) use not_due_memo::NotDueMemo;
pub(crate) use operation_config::{
    ABANDONED_OPERATION_CONFIG_KEY, RECOVERY_ARCHIVE_BOUND_CONFIG_KEY,
    parse_abandoned_operation_after_hours, parse_recovery_archive_bound_gib,
    recovery_archive_bound_bytes,
};
pub(crate) use pass_limits::{
    AUTO_CLEANUP_LAST_REPORT_KEY, AUTO_COMPACTION_MIN_BUDGET, CleanupCohortScanProgress,
};
pub(crate) use policy::{CLEANUP_CONFIG_KEYS, PRUNE_STALE_GIT_LITTER_KEY};
#[cfg(test)]
pub(crate) use proof_git_seam::proof_git_seam_for_test;
pub(crate) use protected_name_checks::regenerable_file_config_line;
pub(crate) use removal_estimates::{estimated_failed_removal_entries, estimated_removed_entries};
pub(crate) use reproof_lanes::{
    OWNERSHIP_REPROOF_DEVICE_RENUMBER, OWNERSHIP_REPROOF_VOLUME_UUID, OwnershipReproofLane,
};
#[cfg(test)]
pub(crate) use reproof_verdict::renumber_reproof_refusal;
pub(crate) use reproof_verdict::{
    REPROOF_ORPHAN_LEGACY_PROOF, RenumberReproofEvidence, ReproofFailure,
    ownership_reproof_decision, ownership_reproof_refusal_counter,
};
pub(crate) use retirement_records::likely_landed_order;
pub(crate) use retirement_views::CapacityRemovalLapPosition;
pub(crate) use selection_limits::{
    KEEP_MEMO_KEY, PRIORITY_MEMO_KEY, RemovalSelection, STEADY_LAP_GROUPS_PER_PASS,
};
pub(crate) use tagged_cache_checks::has_cache_directory_tag;
pub(crate) use unclean_checks::unclean_reason;
pub(crate) use uncommitted_verdict::interrupted_removal_against_index;
#[cfg(test)]
pub(crate) use uncommitted_verdict::stash_made_on_branch;
#[cfg(test)]
pub(crate) use venv_marker_config::MAX_VENV_MARKERS;
pub(crate) use venv_marker_config::{VENV_MARKERS_CONFIG_KEY, parse_venv_markers, venv_markers};
pub(crate) use venv_marker_effective::{
    effective_venv_markers, effective_venv_markers_checked, venv_markers_gained,
    venv_markers_record,
};

pub use blocked_by_ignored::BlockedByIgnored;
pub use built_in_rules::BUILT_IN_REGENERABLE;
pub use capacity_slice::CapacityRemovalSlice;
pub use check_timings::{AutoCleanupCheckTimings, CheckTiming};
pub use checkout_outcomes::{AutoKeptCheckout, AutoRemovedCheckout};
pub use gate_check_counts::AutoCleanupGateChecks;
pub use kept_reason_codes::kept_reason_code;
pub use memo_hits::AutoCleanupMemoHits;
pub use plan_types::AutoCleanupPlan;
pub use policy::AutoCleanupPolicy;
pub use report::{AutoCleanupLanes, AutoCleanupReport, InventoryWait};
pub use retirement_summary::SessionRetirementDeferredReason;
pub use retirement_views::{
    AbandonmentRetirementView, LandedSessionRetirementView, SessionRetirementCursorPosition,
};

mod apply_removal;
mod artifact_marker_removal;
mod blocked_by_ignored;
mod built_in_rules;
mod candidate_removal;
mod candidate_verdict;
mod capacity_pressure;
mod capacity_removal;
mod capacity_slice;
mod check_timings;
mod checkout_groups;
mod checkout_outcomes;
mod checkout_removal;
mod checkout_usage;
mod cohort_accessors;
mod cohort_aliases;
mod cohort_for_removal;
mod cohort_identity_checks;
mod cohort_lookup;
mod cohort_lookup_modes;
mod cohort_resolution_verdict;
mod cohort_scan;
mod cohort_scan_limits;
mod cohort_types;
mod cohort_witness;
mod containment_checks;
mod counting_scan;
mod cursor_store;
mod cursors;
mod disposable_prefixes;
mod empty_directory_checks;
mod entry_points;
mod fast_judging;
mod gate_check_counts;
mod gate_witness_verdict;
mod generated_file_checks;
mod generated_layout_checks;
mod git_removal_time;
mod group_candidate;
mod historical_instance_checks;
mod idle_strip_config;
mod ignored_blocker_checks;
mod ignored_classification_verdict;
mod ignored_status_checks;
mod interrupted_removal_checks;
mod keep_memo;
mod keep_memo_fingerprint;
mod kept_reason_codes;
mod landed_memo_keys;
mod landed_memo_record;
mod landed_memo_types;
mod lane_telemetry;
mod lap_order;
mod likely_landed_retirement;
mod live_overlap_checks;
mod live_path_resolution;
mod live_paths;
mod memo_hits;
mod not_due_memo;
mod not_due_store;
mod operation_config;
mod ownership_reproof_checks;
mod pass_limits;
mod path_absent_checks;
mod plan_entry;
mod plan_selection;
mod plan_types;
mod policy;
mod policy_globs;
mod policy_parse;
mod priority_apply;
mod priority_keep;
mod priority_memo;
mod priority_memo_prune;
mod proof_git_command;
mod proof_git_run;
mod proof_git_seam;
mod protected_name_checks;
mod recorded_usage;
mod registration_checks;
mod removal_attempt_records;
mod removal_estimates;
mod report;
mod report_absorb;
mod report_records;
mod reproof_counters;
mod reproof_lanes;
mod reproof_verdict;
mod retirement_budget;
mod retirement_cursor_store;
mod retirement_limits;
mod retirement_records;
mod retirement_recovery;
mod retirement_summary;
mod retirement_views;
mod selection_limits;
mod session_retirement_page;
mod stash_list_memo;
mod status_records;
mod summary_fields;
mod tagged_cache_checks;
mod unclean_checks;
mod uncommitted_verdict;
mod venv_marker_config;
mod venv_marker_effective;
mod verdict_inputs;

#[cfg(test)]
mod tests;
