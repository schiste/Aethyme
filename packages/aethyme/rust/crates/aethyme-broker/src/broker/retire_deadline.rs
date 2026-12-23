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

/// What a keep code means for the retirement decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodeClass {
    /// Never overridden.
    HardStop,
    /// Not this lane's to remove.
    Scope,
    /// Retried until the deadline, then overridden.
    Transient,
    /// No longer on the decision path: the snapshot replaced it.
    Obsolete,
}

/// The class of one keep code of [`kept_counter`](super::retire).
pub(crate) fn classify(code: &str) -> CodeClass {
    match code {
        "process_using_checkout"
        | "process_use_unknown"
        | "artifact_use_contended"
        | "worktree_locked"
        | "snapshot_nested_repository"
        | "snapshot_index_flags"
        | "snapshot_submodule_unsaved"
        | "snapshot_too_large"
        | "snapshot_deadline"
        | "snapshot_failed" => CodeClass::HardStop,
        "not_closed"
        | "adopted"
        // The closed adopted checkouts the lane does not retire (yet).
        | "adopted_recent"
        | "adopted_foreign_tool"
        | "adopted_outside_pool"
        | "adopted_unregistered"
        | "adopted_nested_worktree"
        | "adopted_pinned"
        | "not_owned"
        | "ownership_unknown"
        | "open_session"
        | "leftover_superseded"
        | "checkout_missing" => CodeClass::Scope,
        "operation_in_progress"
        | "operation_unresolved"
        | "operations_unknown"
        | "operation_state_unknown"
        | "lease_held"
        | "lease_unknown"
        | "gate_running"
        | "gates_unknown"
        | "holder_alive"
        | "holder_unknown"
        | "open_session_unknown"
        | "lifecycle_busy"
        | "changed_session"
        | "changed_head"
        | "changed_tree"
        | "trash_refused"
        | "workspace_lock_busy"
        | "environments_unavailable"
        | "artifact_use_unknown"
        | "artifact_use_unproven"
        | "would_force"
        | "would_remove_dirty"
        // Not about the checkout: this process cannot write the snapshot
        // (a sandbox it inherited, or an environment that refuses the
        // write). Never overridden by the deadline (no snapshot, no
        // removal), asked again from another context.
        | "sandboxed_context"
        | "snapshot_environment_denied"
        | "force_paced"
        | "deadline"
        | "volume_turn_error"
        | "volume_turn_unavailable" => CodeClass::Transient,
        // Everything else: the plan, its limits and the regenerable-ignored
        // catalogue (`plan_refused`, `plan_context_unavailable`,
        // `inspection_failed`, `inspection_deferred`), the archive
        // (`archive_*`, `operation_archive_failed`, `changed_after_archive`),
        // the orphan proof, and the re-check's content verdicts
        // (`changed_ignored`, `changed_uncommitted`, `changed_unclean_*`,
        // `changed_stash`, `changed_operation`, `changed_policy_unavailable`).
        // None of them is produced any more.
        _ => CodeClass::Obsolete,
    }
}

/// Transient keep codes that the deadline must never override.
pub(crate) fn never_overridden(code: &str) -> bool {
    matches!(code, "sandboxed_context" | "snapshot_environment_denied")
}

/// The counter of `prefix` plus `code`, from the fixed set of codes that can
/// be overridden or stop a retirement (anything else counts as `other`).
macro_rules! per_code {
    ($prefix:literal, $code:expr) => {
        match $code {
            "operation_in_progress" => concat!($prefix, "operation_in_progress"),
            "operation_unresolved" => concat!($prefix, "operation_unresolved"),
            "operations_unknown" => concat!($prefix, "operations_unknown"),
            "operation_state_unknown" => concat!($prefix, "operation_state_unknown"),
            "lease_held" => concat!($prefix, "lease_held"),
            "lease_unknown" => concat!($prefix, "lease_unknown"),
            "gate_running" => concat!($prefix, "gate_running"),
            "gates_unknown" => concat!($prefix, "gates_unknown"),
            "holder_alive" => concat!($prefix, "holder_alive"),
            "holder_unknown" => concat!($prefix, "holder_unknown"),
            "open_session_unknown" => concat!($prefix, "open_session_unknown"),
            "lifecycle_busy" => concat!($prefix, "lifecycle_busy"),
            "changed_session" => concat!($prefix, "changed_session"),
            "changed_head" => concat!($prefix, "changed_head"),
            "changed_tree" => concat!($prefix, "changed_tree"),
            "trash_refused" => concat!($prefix, "trash_refused"),
            "workspace_lock_busy" => concat!($prefix, "workspace_lock_busy"),
            "environments_unavailable" => concat!($prefix, "environments_unavailable"),
            "artifact_use_unknown" => concat!($prefix, "artifact_use_unknown"),
            "artifact_use_unproven" => concat!($prefix, "artifact_use_unproven"),
            "force_paced" => concat!($prefix, "force_paced"),
            "process_using_checkout" => concat!($prefix, "process_using_checkout"),
            "process_use_unknown" => concat!($prefix, "process_use_unknown"),
            "artifact_use_contended" => concat!($prefix, "artifact_use_contended"),
            "worktree_locked" => concat!($prefix, "worktree_locked"),
            "snapshot_nested_repository" => concat!($prefix, "snapshot_nested_repository"),
            "snapshot_index_flags" => concat!($prefix, "snapshot_index_flags"),
            "snapshot_submodule_unsaved" => concat!($prefix, "snapshot_submodule_unsaved"),
            "snapshot_too_large" => concat!($prefix, "snapshot_too_large"),
            "snapshot_deadline" => concat!($prefix, "snapshot_deadline"),
            "snapshot_failed" => concat!($prefix, "snapshot_failed"),
            _ => concat!($prefix, "other"),
        }
    };
}

/// Counter of one overridden code of a forced removal.
pub(crate) fn forced_counter(code: &str) -> &'static str {
    per_code!("checkout_retirement_forced_", code)
}

/// Counter of one code a report-only run would override.
pub(crate) fn would_force_counter(code: &str) -> &'static str {
    per_code!("checkout_retirement_would_force_", code)
}

/// Counter of one hard stop.
pub(crate) fn hard_stop_counter(code: &str) -> &'static str {
    per_code!("checkout_retirement_hard_stop_", code)
}

/// A checkout removed (or, in report-only mode, that would be removed) past
/// its deadline.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ForceRecord {
    pub(crate) age_ms: i64,
    pub(crate) at_ms: i64,
    /// The transient keep codes the deadline overrode.
    pub(crate) codes: Vec<String>,
}

/// The decision of one judgement against the deadline: whether the checkout
/// is past it, and which transient keeps it overrode.
#[derive(Debug)]
pub(super) struct Deadline {
    pub(super) age_ms: i64,
    pub(super) past: bool,
    pub(super) overridden: Vec<&'static str>,
    /// The closed session's leases are released just before the removal.
    pub(super) release_leases: bool,
}

impl Deadline {
    /// The deadline of `session` at `now_ms`: `closed_at`, or
    /// `cleanup_completed_at` for the leftover folder of a cleaned session.
    /// A session with no recorded anchor is never past it.
    pub(super) fn of(session: &Session, now_ms: i64) -> Self {
        let leftover = session.cleanup_state == crate::SessionCleanupState::Cleaned;
        let anchor = if leftover {
            session.cleanup_completed_at.or(session.closed_at)
        } else {
            session.closed_at
        };
        let age_ms = anchor.map_or(0, |anchor| now_ms.saturating_sub(anchor));
        Self {
            age_ms,
            past: anchor.is_some() && age_ms >= FORCE_AFTER_MS,
            overridden: Vec::new(),
            release_leases: false,
        }
    }

    /// A transient condition holds. Inside the window it keeps the checkout
    /// (`Some`); past the deadline it is overridden and recorded (`None`).
    pub(super) fn transient(&mut self, code: &'static str) -> Option<RetireOutcome> {
        debug_assert_eq!(classify(code), CodeClass::Transient, "{code}");
        // The snapshot could not be written here: no deadline makes removal
        // without one acceptable.
        debug_assert!(!never_overridden(code), "{code} is never overridden");
        if self.past {
            if !self.overridden.contains(&code) {
                self.overridden.push(code);
            }
            None
        } else {
            Some(RetireOutcome::Kept(code))
        }
    }
}

/// The keep code of a snapshot failure. Most are hard stops; the two a
/// different context could avoid (`sandboxed_context`,
/// `snapshot_environment_denied`) are transient, and none is overridden by
/// the deadline.
pub(super) fn snapshot_keep_code(error: &super::snapshot::SnapshotError) -> &'static str {
    match error.cause() {
        "nested_repository" => "snapshot_nested_repository",
        "index_flags" => "snapshot_index_flags",
        "submodule_unsaved" => "snapshot_submodule_unsaved",
        "too_large" => "snapshot_too_large",
        "deadline" => "snapshot_deadline",
        "environment_denied" => "snapshot_environment_denied",
        "sandboxed" => "sandboxed_context",
        _ => "snapshot_failed",
    }
}

/// The outcome of a snapshot failure of a retirement judgement. Every
/// failure keeps the checkout and none is overridden by the deadline. Most
/// are hard stops about the checkout; a snapshot this context cannot write
/// (`sandboxed_context`, `snapshot_environment_denied`) is transient and not
/// counted as a hard stop.
pub(super) fn snapshot_failure_outcome(
    error: &super::snapshot::SnapshotError,
) -> Result<RetireOutcome, BrokerOpError> {
    let code = snapshot_keep_code(error);
    if classify(code) == CodeClass::HardStop {
        return super::retire::retire_hard_stop(code);
    }
    Ok(RetireOutcome::Kept(code))
}

/// The keep code of a refused move into the trash, from the refusal's words
/// (the move reports a `String`).
pub(super) fn trash_refusal_code(reason: &str) -> &'static str {
    if reason.contains("a process uses the checkout")
        || reason.contains("process use of the checkout is unknown")
    {
        "process_using_checkout"
    } else if reason.contains("its lock is somebody else's protection") {
        "worktree_locked"
    } else if reason.contains("environments bound to the checkout could not be destroyed") {
        "environments_unavailable"
    } else if reason.contains("JJ workspace lock stayed busy") {
        "workspace_lock_busy"
    } else {
        "trash_refused"
    }
}

impl Broker {
    /// Whether a checkout past its deadline is removed (and not only
    /// reported).
    pub(crate) fn retirement_force_enabled(&self) -> bool {
        match self.store_ref().meta_get(FORCE_ENABLED_KEY) {
            Ok(Some(value)) => match value.trim() {
                "true" => true,
                "false" => false,
                _ => FORCE_ENABLED_DEFAULT,
            },
            _ => FORCE_ENABLED_DEFAULT,
        }
    }

    /// Record a forced removal and count each overridden code.
    pub(super) fn record_forced_retirement(&self, session_id: i64, deadline: &Deadline) {
        for code in &deadline.overridden {
            crate::phase_telemetry::add(forced_counter(code), std::time::Duration::ZERO);
        }
        self.store_force_record(FORCED_KEY, session_id, deadline);
        self.forget_force_record(WOULD_FORCE_KEY, session_id);
    }

    /// Record that a report-only run would remove the checkout, and count
    /// each code it would override.
    pub(super) fn record_would_force_retirement(&self, session_id: i64, deadline: &Deadline) {
        for code in &deadline.overridden {
            crate::phase_telemetry::add(would_force_counter(code), std::time::Duration::ZERO);
        }
        self.store_force_record(WOULD_FORCE_KEY, session_id, deadline);
    }

    fn store_force_record(&self, key: &'static str, session_id: i64, deadline: &Deadline) {
        let record = ForceRecord {
            age_ms: deadline.age_ms,
            at_ms: crate::clock::epoch_ms(),
            codes: deadline
                .overridden
                .iter()
                .map(|code| (*code).to_owned())
                .collect(),
        };
        crate::warn_unrecorded(
            "record a checkout retirement deadline decision",
            self.update_meta_json(
                key,
                |records: &mut std::collections::BTreeMap<i64, ForceRecord>| {
                    records.insert(session_id, record.clone());
                    while records.len() > RECORDS_MAX {
                        records.pop_first();
                    }
                },
            ),
        );
    }

    /// Drop a session's record once its checkout is gone or its keeps clear.
    pub(super) fn forget_force_record(&self, key: &'static str, session_id: i64) {
        if self.force_records(key).contains_key(&session_id) {
            crate::warn_unrecorded(
                "forget a checkout retirement deadline record",
                self.update_meta_json(
                    key,
                    |records: &mut std::collections::BTreeMap<i64, ForceRecord>| {
                        records.remove(&session_id);
                    },
                ),
            );
        }
    }

    pub(crate) fn force_records(
        &self,
        key: &'static str,
    ) -> std::collections::BTreeMap<i64, ForceRecord> {
        self.meta_json(key)
    }

    #[cfg(test)]
    pub(crate) fn checkout_retirement_forced_for_test(
        &self,
    ) -> std::collections::BTreeMap<i64, ForceRecord> {
        self.force_records(FORCED_KEY)
    }

    /// The would-force set as `broker gc plan --json` shows it.
    pub(crate) fn checkout_retirement_would_force_report(
        &self,
    ) -> Vec<crate::retention::GcRetirementWouldForce> {
        self.force_records(WOULD_FORCE_KEY)
            .into_iter()
            .map(
                |(session_id, record)| crate::retention::GcRetirementWouldForce {
                    session_id,
                    age_ms: record.age_ms,
                    overridden_codes: record.codes,
                },
            )
            .collect()
    }
}

#[cfg(all(test, unix))]
mod tests;
