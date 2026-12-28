//! Retire a closed session's checkout once, at close: decide, rename, delete.
//!
//! A closed checkout used to wait for a removal lane that re-read every live
//! session and re-resolved every live path per page, kept it for any of
//! some fifteen reasons, paused on memory pressure, and only began after a
//! 24 hour grace. On a busy repository that removed one checkout per 45
//! minutes against dozens created.
//!
//! [`Broker::retire_closed_checkout`] judges one checkout: a closed
//! session's folder, spawned by the broker (or adopted, when `[cleanup]
//! retire_adopted_checkouts_after_days` allows it), not superseded and owned.
//! Two kinds of refusal keep it for a later run under a named counter:
//!
//! - transient keeps (a live holder, an open session on the path, a lease, a
//!   gate, an operation). Three days after the close they are overridden for
//!   a spawned checkout, a bounded number per run;
//! - hard stops, never overridden: a process using the folder or an unknown
//!   process observation, a contended artifact-use lock, a foreign worktree
//!   lock, any snapshot failure.
//!
//! Before anything is claimed, the checkout's state is snapshotted to
//! `refs/aethyme/snapshots/<session-id>` ([`super::snapshot`]). Under the
//! lifecycle claim HEAD and the working tree must still match the snapshot.
//! No recovery archive is written, and ignored files are not kept. See
//! `docs/architecture/checkout-lifecycle.md`.
//!
//! Removal moves the folder into the pool's private broker trash with
//! `renameat(2)` and drops the Git registration (`checkout_trash`); the host
//! deleter later unlinks the entries recorded at rename time.
//! [`Broker::run_checkout_retirement`] is the worker lane: it walks closed
//! sessions that still have a checkout by session-id cursor, then drains the
//! trash. A close also tries its own checkout inline.

use super::*;
use std::time::Instant;

use archive_lookup::ArchiveLookup;
use catchup_limits::{
    DELETER_LOCK_POLL, DELETER_LOCK_WAIT, TRASH_CATCHUP_BUSY_MAX, TRASH_CATCHUP_FOREGROUND_GAP,
    TRASH_CATCHUP_GAP, TRASH_CATCHUP_LANE_LOCK_WAIT, TRASH_CATCHUP_LANE_RETRY,
    TRASH_CATCHUP_OWN_RECHECK, TRASH_CATCHUP_WAITER_FRESH, trash_catchup_busy_gap,
};
use commit_scopes::RunProcessUseScope;
use drain_budget::{next_trash_growing_runs, retirement_sweep_deadline, trash_drain_deadline};
use drain_options::{DrainOptions, trash_row_devices};
use finish_keeps::bounded_detail;
use keep_codes::{kept_counter, remembered_keep};
use keep_limits::{
    RETIRE_INLINE_BUDGET, RETIRE_INLINE_MIN_BUDGET, RETIRE_KEEP_BACKOFF_MS, RETIRE_KEEP_DETAIL_MAX,
    RETIRE_KEEPS_MAX, RETIRE_PROCESS_USE_BUDGET, RETIRE_PROCESS_USE_RETRY_LIMIT,
    WORKSPACE_LOCK_BUSY_BACKOFF_MS,
};
use keep_records::{keep_is_current, keep_is_report_only};
use meta_keys::{
    CHECKOUT_LANE_LOCK_REAPED_AT_KEY, CHECKOUT_RETIREMENT_CLEANED_CURSOR_KEY,
    CHECKOUT_RETIREMENT_CURSOR_KEY, CHECKOUT_RETIREMENT_PIN_CURSOR_KEY,
    CHECKOUT_RETIREMENT_PINS_PRUNED_AT_KEY, UNSANDBOXED_LAP_RECORD_GAP_MS,
};
use pass_limits::{
    LANE_LOCK_REAP_MAX_ATTEMPTS, LANE_LOCK_REAP_MIN_AGE, RETIRE_LAP_BACKLOG_AT, RETIRE_PAGE,
    RETIRE_PIN_CANDIDATES_MAX, RETIRE_PIN_PRUNE_BUDGET, RETIRE_SUPERSEDED_MAX,
    RETIRED_PIN_CHECKS_PER_RUN, closed_lap_floor, lane_lock_reap_due, retire_pin_prune_due,
};
#[cfg(test)]
use pass_limits::{RETIRE_LAP_BACKLOG_MIN_SHARE, RETIRE_PIN_PRUNE_INTERVAL_MS};
#[cfg(test)]
use pass_shares::retirement_run_has_other_work;
use pass_shares::{
    RETIRE_CLEANED_LAP_MIN_SHARE, RETIRE_IDLE_STRIP_BACKLOG_AT,
    RETIRE_IDLE_STRIP_BACKLOG_MIN_SHARE, RETIRE_IDLE_STRIP_MIN_SHARE, RETIRE_LAP_MIN_SHARE,
    RETIRE_PARK_MIN_SHARE, RETIRE_STRIP_MIN_SHARE, retirement_run_busy,
    retirement_run_busy_ignoring_lane_ownership,
};
use reports::checkout_keep_key;
use restore_notes::snapshot_next_action;
use run_state::RETIRE_INSPECTION_MIN_LEFT;
#[cfg(test)]
use schedule_limits::RETIRE_ARCHIVE_BOUND_INTERVAL_MS;
use schedule_limits::{
    RETIRE_ARCHIVE_BOUND_RESERVE, RETIRE_BUSY_RECHECK_MS, RETIRE_IDLE_RECHECK_MS,
    archive_bound_due, closed_lap_first, open_paths_allowance,
};
use snapshot_git::{git_bytes_with_input, restore_snapshot_into};
use store_meta::{update_store_meta_json, update_store_meta_json_classified};
use trash_free_records::{
    record_checkout_trash_row_classified_in, record_checkout_trash_row_in,
    record_unattended_work_signal_in, request_checkout_retirement_run_in,
};
#[cfg(test)]
use verification_slot_move::slot_is_under_temporary_root;

pub(super) use adopted_scope::{AdoptedIdentity, AdoptedMoveScope, adopted_move_admitted};
pub(super) use commit_scopes::ArchivedCommitsScope;
pub(super) use finish_scope::{FinishRetirementScope, in_finish_retirement};
pub(super) use identity_scopes::{CheckoutIdentityProvenScope, SnapshotCoversScope};
pub(super) use lane_scope::{RetirementLaneScope, in_retirement_lane};
pub(super) use live_paths::resolve_live_paths_for_lane;
pub(super) use orphan_scope::OrphanRemovalScope;
pub(super) use outcomes::retire_hard_stop;
pub(super) use reports::run_git_text;
pub(super) use restore_notes::peek_last_checkout_restore;
pub(super) use store_meta::MetaUpdateFailure;

pub(crate) use adopted::AdoptedRetirementReport;
pub(crate) use catchup_limits::{
    TRASH_CATCHUP_LOCK_FILE, TRASH_CATCHUP_MAX_LAPS, TRASH_CATCHUP_SLICE, TRASH_CATCHUP_WAITER_FILE,
};
pub(crate) use catchup_types::{
    CatchupLaneState, StaleTrashReconcile, TrashCatchupBounds, TrashCatchupEnd, TrashCatchupReport,
};
pub(crate) use finish_keeps::{FINISH_KEEPS_KEY, FinishKeep};
pub(crate) use keep_limits::{ProcessUseFailure, process_use_failure};
pub(crate) use keep_records::RetireKeep;
pub(crate) use lane::{
    RETIRE_LANE_IDLE_ADVICE_AT, RetirementLaneRecord, retirement_lane_lock_path,
};
pub(crate) use meta_keys::{
    ARCHIVED_SESSIONS_KEY, CHECKOUT_RETIREMENT_DUE_KEY, CHECKOUT_RETIREMENT_IN_PROGRESS_KEY,
    CHECKOUT_RETIREMENT_KEEPS_KEY, CHECKOUT_RETIREMENT_PROGRESS_KEY,
    CHECKOUT_RETIREMENT_SANDBOXED_KEY, CHECKOUT_RETIREMENT_SUPERSEDED_KEY,
    CHECKOUT_RETIREMENT_TOO_LARGE_KEY, CHECKOUT_RETIREMENT_TRASH_ROWS_KEY,
    CHECKOUT_RETIREMENT_TRASHED_SESSIONS_KEY, CHECKOUT_RETIREMENT_UNSANDBOXED_LAP_KEY,
    KEEP_DECISION_VERSION, retirement_trashed_session_ids_in,
};
pub(crate) use outcomes::RetireOutcome;
pub(crate) use pass_limits::RETIRE_ARCHIVE_MAX_BYTES;
pub(crate) use reports::{CheckoutRetirementProgress, CheckoutRetirementReport};
pub(crate) use restore_notes::take_last_checkout_restore;
pub(crate) use restore_types::{CheckoutRestored, SnapshotRestore};
pub(crate) use restored_dependencies::{is_operation_archive, restore_incomplete_reason};
pub(crate) use run_state::RetireRun;
pub(crate) use schedule_limits::{RETIRE_STALLED_RUNS, TRASH_GROWING_RUNS_ADVICE_AT};
pub(crate) use verification_slot_move::trash_verification_slot_in;

mod adopted;
mod adopted_nested;
mod adopted_scope;
mod archive_lookup;
mod artifact_use_checks;
mod catchup_lane_checks;
mod catchup_lap_removal;
mod catchup_limits;
mod catchup_process_removal;
mod catchup_types;
mod catchup_waiters;
mod checkout_recreation;
mod closed_checkout_removal;
mod closed_judgement_removal;
mod commit_scopes;
mod drain_budget;
mod drain_options;
mod drain_policy;
mod drain_removal;
mod finish_keeps;
mod finish_scope;
mod identity_scopes;
mod inline_removal;
mod keep_codes;
mod keep_limits;
mod keep_records;
mod keep_removal;
mod keep_reports;
mod keep_verdict;
mod lane;
mod lane_days;
mod lane_lock_removal;
mod lane_scope;
mod lap_removal;
mod live_paths;
mod meta_access;
mod meta_keys;
mod orphan_scope;
mod outcomes;
mod pass_limits;
mod pass_shares;
mod process_use_checks;
mod reflog_pins;
mod reports;
mod restore_notes;
mod restore_types;
mod restored_dependencies;
mod retired_pin_removal;
mod run_begin;
mod run_removal;
mod run_state;
mod sandbox_marks;
mod schedule_limits;
mod snapshot_git;
mod snapshot_recreation;
mod stale_row_removal;
mod store_meta;
mod tombstone_checks;
mod trash_admission_checks;
mod trash_free_records;
mod trash_rows;
mod trash_status;
mod trashed_records;
mod verification_slot;
mod verification_slot_move;

#[cfg(test)]
thread_local! {
    /// Tests only: every reflog pin fails.
    static PIN_FAILS_FOR_TESTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

thread_local! {
    /// Set while the retirement lane (or inline retirement) runs on this
    /// thread: a refused trash move then keeps the checkout instead of
    /// falling back to a synchronous `git worktree remove`.
    static RETIREMENT_LANE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The open-file observation of the retirement run judging the checkout
    /// on this thread: the rename reuses it instead of taking another.
    static RUN_PROCESS_USE: std::cell::RefCell<Option<std::rc::Rc<crate::reclaim::OpenFileSnapshot>>> =
        const { std::cell::RefCell::new(None) };
    /// The session whose checkout a snapshot holds, and whether its recorded
    /// holder was judged past the retirement deadline: its move into the
    /// trash neither refuses for an operation in progress nor pins reflog
    /// commits (the snapshot's envelope pins them).
    static SNAPSHOT_COVERS: std::cell::Cell<Option<(i64, bool)>> =
        const { std::cell::Cell::new(None) };
    /// An orphaned checkout (its Git registration is gone) is being moved into
    /// the trash: there is no operation state to read.
    static ORPHAN_REMOVAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The session whose checkout identity the caller proved under its own
    /// claim: the reuse guard may pass a creation time it cannot read.
    static IDENTITY_PROVEN_BY_CALLER: std::cell::Cell<Option<i64>> =
        const { std::cell::Cell::new(None) };
    /// Live sessions' resolved checkout paths, by session id and recorded
    /// path, while the lane runs on this thread: each live-checkout check of
    /// the lane resolves only sessions it has not seen (a new session, or one
    /// whose recorded path changed) instead of every live path again.
    static LANE_LIVE_PATHS: std::cell::RefCell<
        Option<std::collections::HashMap<(i64, String), crate::auto_cleanup::ResolvedWorktreePath>>,
    > = const { std::cell::RefCell::new(None) };
}

thread_local! {
    /// Commits a verified recovery archive's bundle carries for the checkout
    /// being moved on this thread: they, and their ancestors, need no pin.
    static ARCHIVED_COMMITS: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
thread_local! {
    /// Make the next snapshot restores on this thread fail outright.
    pub(super) static FAIL_SNAPSHOT_RESTORE: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

thread_local! {
    /// The session whose checkout `finish` is removing on this thread, after
    /// proving it clean and delivered under the lifecycle claim.
    static FINISH_RETIREMENT: std::cell::Cell<Option<i64>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Test seam: runs after the plan, before the lifecycle claim.
    pub(super) static BEFORE_RETIRE_CLAIM: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        const { std::cell::RefCell::new(None) };
    /// Test seam: runs once a retirement run resolved the open paths.
    pub(super) static AFTER_OPEN_PATHS: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn run_before_retire_claim() {
    BEFORE_RETIRE_CLAIM.with(|hook| {
        if let Some(hook) = hook.borrow_mut().as_mut() {
            hook();
        }
    });
}

#[cfg(not(test))]
fn run_before_retire_claim() {}

thread_local! {
    static LAST_CHECKOUT_RESTORE: std::cell::RefCell<Option<CheckoutRestored>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(all(test, unix))]
mod tests;
