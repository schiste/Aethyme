//! Budgets and waits of retirement and rotation work.

use super::*;

/// Each whole-checkout pass has its own bounded tranche; the cursor resumes
/// after candidates inspected before this deadline.
pub(in super::super) const AUTO_CHECKOUT_CLEANUP_WORKER_PASS_BUDGET: Duration =
    Duration::from_secs(30);

/// A due session-retirement request keeps its own tranche in the detached
/// worker, even when the physical checkout-cleanup lane is cooling down.
pub(in super::super) const SESSION_RETIREMENT_WORKER_RESERVE: Duration = Duration::from_secs(30);

pub(in super::super) const SESSION_RETIREMENT_WORKER_PASS_BUDGET: Duration =
    Duration::from_secs(30);

/// Wall time one background worker run may spend on session retirement, in
/// passes of at most [`SESSION_RETIREMENT_WORKER_PASS_BUDGET`]. A database-only
/// decline or a memo hit costs milliseconds and an abandonment-window close
/// tens of milliseconds; a full landed proof costs the content search (2.5 to
/// 27 s measured) plus a worktree scan and at most one throttled open-file
/// observation. Two minutes per run covers roughly ten full proofs, or
/// hundreds of cheap judgements, so about 280 open sessions are examined
/// within an hour of worker runs. Each pass still yields to a waiting
/// foreground GC command and stops on critical memory pressure (the
/// warning level only slows it).
pub(in super::super) const SESSION_RETIREMENT_WORKER_RUN_BUDGET: Duration =
    Duration::from_secs(120);

// One pass can inspect up to 128 open sessions. Keep serialized report size
// bounded even when every inspected session has an unresolved reason.
pub(in super::super) const SESSION_RETIREMENT_WORKER_MAX_PASSES: usize = 16;

pub(in super::super) const SESSION_RETIREMENT_WORKER_RETRY_MS: i64 = 10 * 60_000;

/// How long a retirement pass waits for the GC lock before it gives up the
/// rest of its tranche. A foreground command's inline pass holds the lock
/// for a fraction of a second; giving up at once used to defer retirement
/// for ten minutes whenever a run started next to one.
pub(in super::super) const SESSION_RETIREMENT_GC_LOCK_WAIT: Duration = Duration::from_secs(5);

pub(in super::super) const SESSION_RETIREMENT_GC_LOCK_POLL: Duration = Duration::from_millis(100);

/// After a retirement pass that found the GC lock held through its wait.
pub(in super::super) const SESSION_RETIREMENT_LOCK_BUSY_RETRY_MS: i64 = 60_000;

/// The retirement share of a worker run with `remaining` of the run left:
/// up to [`SESSION_RETIREMENT_WORKER_RUN_BUDGET`], and never less than
/// [`SESSION_RETIREMENT_WORKER_RESERVE`], whatever the removal lane before it
/// used, failed or overran.
pub(in super::super) fn worker_retirement_run_budget(remaining: Duration) -> Duration {
    remaining
        .min(SESSION_RETIREMENT_WORKER_RUN_BUDGET)
        .max(SESSION_RETIREMENT_WORKER_RESERVE)
}

/// A general foreground sweep reserves up to one cleanup-worker pass for
/// whole-checkout work, while leaving at least half of the pass for caches.
pub(in super::super) const AUTO_CHECKOUT_CLEANUP_FOREGROUND_RESERVE: Duration =
    AUTO_CHECKOUT_CLEANUP_WORKER_PASS_BUDGET;

/// Broker open checks only for rotation-debt control entries. A small bound
/// keeps this crash-gap probe cheap even when the shared cache root is wide.
pub(in super::super) const PREPARATION_ROTATION_DEBT_PROBE_MAX_ENTRIES: usize = 512;

pub(in super::super) const PREPARATION_ROTATION_DEBT_PROBE_BUDGET: Duration =
    Duration::from_millis(20);

/// Most a broker open may spend on the artifact sweep, whatever the policy
/// budget or disk pressure. Broker open runs before every command, including
/// the agent hook on every tool call; a larger or pressure-scaled pass belongs
/// to commands that are about reclaiming disk (`gc sweep`, `finish`).
pub const INLINE_ARTIFACT_SWEEP_BUDGET_MS: u64 = 250;

/// Minimum spacing between inline continuations of an unfinished sweep,
/// before the pressure divisor (so hourly-cadence pressure resumes about every
/// 25 seconds rather than on every command).
pub(in super::super) const INLINE_PARTIAL_PASS_SPACING_MS: i64 = 10 * 60_000;
