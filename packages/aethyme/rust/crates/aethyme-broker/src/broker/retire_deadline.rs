//! The deadline of a closed checkout's retirement.
//!
//! A closed checkout used to stay for good when any proof failed (a
//! remembered keep retried with no end date). Now every removal is preceded
//! by a snapshot ([`super::snapshot`]), which holds the work the old proofs
//! and archives protected, and a checkout still refused three days after its
//! deadline anchor (`closed_at`, or `cleanup_completed_at` for the leftover
//! folder of a cleaned session) is removed anyway, with the overridden
//! reasons recorded.
//!
//! Every keep code is in one class ([`classify`]):
//!
//! - hard stop: never overridden (a process uses the checkout or its use is
//!   unknown, a live artifact producer, any snapshot failure, a worktree
//!   lock somebody else placed);
//! - scope: not this lane's to remove;
//! - transient: retried until the deadline, then overridden;
//! - obsolete: off the decision path (the snapshot replaced it).
//!
//! The forced removal itself is behind [`FORCE_ENABLED_DEFAULT`] (or the meta
//! key [`FORCE_ENABLED_KEY`]): until enforcement is on, the lane computes
//! everything, counts it, lists the checkouts in `broker gc plan --json`
//! (`checkout_retirement_would_force`) and keeps them.

use super::retire::RetireOutcome;
use super::*;

mod codes;
mod counters;
mod force_record_removal;
mod force_records;
mod judgement;
mod outcomes;
#[cfg(all(test, unix))]
mod tests;

pub(crate) use codes::CodeClass;
pub(crate) use codes::classify;
pub(crate) use codes::never_overridden;
pub(crate) use counters::forced_counter;
pub(crate) use counters::hard_stop_counter;
pub(crate) use counters::would_force_counter;
pub(super) use judgement::Deadline;
pub(crate) use judgement::ForceRecord;
pub(super) use outcomes::snapshot_failure_outcome;
#[cfg(test)]
pub(super) use outcomes::snapshot_keep_code;
pub(super) use outcomes::trash_refusal_code;

/// How long after its deadline anchor a refused checkout is removed anyway.
pub(crate) const FORCE_AFTER_MS: i64 = 3 * 24 * 3_600_000;

/// Forced removals one worker run makes at most.
pub(crate) const FORCED_PER_RUN: usize = 20;

/// Whether a checkout past its deadline is removed, when
/// [`FORCE_ENABLED_KEY`] says nothing. Enforcement is switched on by changing
/// this one value.
pub(crate) const FORCE_ENABLED_DEFAULT: bool = true;

/// Meta key overriding [`FORCE_ENABLED_DEFAULT`] (`true` or `false`).
pub(crate) const FORCE_ENABLED_KEY: &str = "checkout_retirement.force_enabled";

/// Meta key: the checkouts removed past their deadline, with the codes
/// overridden (JSON: session id to [`ForceRecord`]).
pub(crate) const FORCED_KEY: &str = "checkout_retirement.forced";

/// Meta key: the checkouts a report-only run would have removed.
pub(crate) const WOULD_FORCE_KEY: &str = "checkout_retirement.would_force";

/// Records kept per key at most; the lowest session ids go first.
const RECORDS_MAX: usize = 4_096;
