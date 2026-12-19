//! Park the checkout of an idle open session: snapshot it, then remove it.
//!
//! A stale or idle session is often kept on purpose (an unmerged pull
//! request, work someone may resume), yet its checkout is reconstructible
//! from its snapshot ([`super::snapshot`]). On the busiest repository 613
//! registered worktrees against 37 active or idle sessions made every
//! `git worktree list`, `status` and `for-each-ref` call, and every gc pass,
//! pay for the 416 stale ones.
//!
//! Parking frees the worktree and keeps the session open. It is one step of
//! the retirement run ([`Broker::park_stale_checkouts`], after the idle
//! strip), under the same pacing, lifecycle claim and trash path as a
//! closed checkout's retirement: the checkout is moved into the pool's
//! private trash by `remove_checkout_through_trash` and the host deleter
//! unlinks it later; nothing is deleted inline. The session branch ref and
//! the snapshot ref are kept (the snapshot of an open session never
//! expires, see `aethyme_refs`).
//!
//! Two routes lead to a park (judged by [`Broker::park_verdict`], cheapest
//! first; each refusal has its own counter, `checkout_park_refused_<reason>`):
//!
//! - **Clean** (as before): the session is recorded stale and its holder was
//!   seen gone for longer than the stale grace, with no unexpired explicit
//!   lease. Only a checkout whose snapshot holds nothing beyond a HEAD that
//!   the session branch contains is parked this way.
//! - **Idle** (the owner's rule): the session is stale or idle and its last
//!   activity is [`PARK_IDLE_AFTER_MS`] (3 days) old, and the checkout shows
//!   no file activity in that time ([`super::strip_idle::recent_file_activity`]:
//!   `HEAD`, the newest reflog entry's own timestamp, a changed file's time).
//!   A holder that is still alive does not block, only a process using the
//!   checkout does. Such a checkout may be dirty: staged, unstaged and
//!   untracked files, an operation in progress, commits only the checkout
//!   holds. Parking it is behind [`PARK_DIRTY_ENABLED_KEY`] (default on; off
//!   is report-only, `checkout_park_would_park_dirty`).
//!
//! Hard stops, never overridden: a process with its working directory or an
//! open file in the checkout (by an observation no older than
//! `PROCESS_USE_FRESH_FOR` at the move), a contended artifact-use lock, a
//! running gate, any snapshot refusal (`nested_repository`,
//! `index_flags`, `submodule_unsaved`, `too_large`, `environment_denied`), and
//! a sandboxed context (nothing is parked at all). An unresolved or unknown
//! operation record refuses before the idle window and is overridden after it
//! (counters `checkout_park_operation_unresolved_overridden` and
//! `checkout_park_operation_unknown_overridden`): the record stays, and a
//! reused session restores from the snapshot.
//!
//! The order is the retirement decision's: the verdict, then the snapshot
//! outside the claim under its own fresh budget ([`PARK_SNAPSHOT_BUDGET`],
//! not a share of the pass: a snapshot on an external disk outran the share
//! on every checkout), then under the lifecycle claim the HEAD and the
//! working-tree hash are compared with the snapshot's and the move keeps its
//! own budget. A pass ends (`more_remaining`) after the first snapshot that
//! needed more than the share, so the extra time is spent once per pass
//! (`checkout_park_pass_stopped_after_snapshot`). The snapshot replaces the old proofs
//! (pushed, clean, no stash, regenerable ignored files).
//!
//! The parked state is recorded in the broker meta table (JSON session id to
//! branch, HEAD, path and the snapshot's envelope) before the move and rolled
//! back if the checkout did not move. A session parked with unsaved work is
//! not clean: [`Broker::parked_head`] answers `None` for it, so no automatic
//! close lane takes it for a clean checkout, and the stale-session policy
//! classes it unpushed ([`Broker::parked_holds_unsaved_work`]). Explicit
//! leases and claims are never released by a park; implicit leases are a
//! projection of the checkout's diff and stay as recorded while it is
//! absent.
//!
//! Restore is [`Broker::restore_parked_checkout`]: under the lifecycle claim
//! it recreates the checkout at the recorded path. A park that held unsaved
//! work comes back from its snapshot (`git stash apply --index`, the off-branch
//! and base-moved handling of a retired checkout's reuse, reported as
//! `restore.snapshot`); a clean one from the local branch, else the
//! remote-tracking branch, else the recorded commit, with the HEAD verified.
//! The session commands that need a checkout restore on their own
//! ([`command_restores_parked_checkout`]); `start --reuse` goes through
//! `recreate_retired_checkout`. A parked session judged landed or abandoned
//! closes without a checkout: the retirement lap records it cleaned from its
//! trash tombstone, and the parked record is dropped as soon as the session
//! is no longer open.

use super::*;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Meta key: parked sessions (JSON: session id to [`ParkedCheckout`]).
pub(crate) const CHECKOUT_PARKED_KEY: &str = "checkout_park.parked";
/// Meta key: sessions refused for a reason that lasts (JSON: session id to
/// `[last_activity_at, refused_at_ms]`); not examined again for
/// [`PARK_REFUSAL_BACKOFF_MS`] unless their activity moves, so the same
/// refused sessions cannot take every pass.
const CHECKOUT_PARK_REFUSED_KEY: &str = "checkout_park.refused";
/// Meta key: the sessions in [`CHECKOUT_PARK_REFUSED_KEY`] whose refusal is
/// the report-only `would_park_dirty` (JSON: list of session ids). The
/// refusal record carries no reason, so this is what lets turning
/// [`PARK_DIRTY_ENABLED_KEY`] on end those refusals at once. A refusal
/// written before this record existed has no entry and ends with its back-off.
const CHECKOUT_PARK_REPORT_ONLY_KEY: &str = "checkout_park.refused_report_only";
/// Parks per pass, at most.
pub(crate) const PARKS_PER_PASS: usize = 10;
/// Sessions examined per pass, at most (each may ask the remote once).
const EXAMINED_PER_PASS: usize = 40;
/// How long a lasting refusal keeps a session from being examined again.
const PARK_REFUSAL_BACKOFF_MS: i64 = 2 * 3_600_000;
/// Remembered records at most; the lowest ids go first.
const PARK_MEMO_MAX: usize = 16_384;
/// The longest one checkout may take to judge and move.
const PARK_CHECKOUT_BUDGET: Duration = Duration::from_secs(20);
/// The budget of the claimed half of a park (the identity proof, the
/// re-checks, the reflog pins and the move into the trash), given afresh
/// after the verdict: the verdict, the remote listing and the pass's own
/// share can leave nothing of the run's deadline, and Git calls under a
/// spent deadline stop at once ("stopped at its limit"), so the pins refused
/// the move on every checkout that passed its verdict.
const PARK_MOVE_BUDGET: Duration = Duration::from_secs(30);
/// The budget of a park's snapshot, given afresh after the verdict and not
/// derived from the pass's share of the run: half of what the share left
/// (7 to 8 s on the busiest repository) ended every snapshot of a checkout on
/// an external disk at its deadline (`checkout_snapshot_failed_deadline`), so
/// nothing ever parked. Retirement's snapshots there took 5 s at the median
/// and 23 s at the worst; 60 s is more than twice that worst case and half of
/// [`super::snapshot::SNAPSHOT_BUDGET`], the most any snapshot may take. A
/// snapshot that completes is kept and reused (`checkout_snapshot_reused`) by
/// the next attempt, so even a park that refuses afterwards costs little the
/// second time. Bounded by [`ParkReport::more_remaining`]: a pass ends after
/// the first snapshot that needed more than the pass's share.
const PARK_SNAPSHOT_BUDGET: Duration = Duration::from_secs(60);
const _: () = assert!(PARK_SNAPSHOT_BUDGET.as_secs() <= super::snapshot::SNAPSHOT_BUDGET.as_secs());
/// How long a session must have been stale or idle before a checkout that
/// may hold unsaved work is parked: the retirement deadline's three days.
pub(crate) const PARK_IDLE_AFTER_MS: i64 = super::retire_deadline::FORCE_AFTER_MS;
/// Whether a checkout holding unsaved work (a snapshot with more than its
/// HEAD, or a HEAD off the session branch) is parked, when
/// [`PARK_DIRTY_ENABLED_KEY`] says nothing. On since the report-only counter
/// never fired on the busiest repository; `false` in the meta key returns to
/// report-only.
pub(crate) const PARK_DIRTY_ENABLED_DEFAULT: bool = true;
/// Meta key overriding [`PARK_DIRTY_ENABLED_DEFAULT`] (`true` or `false`).
pub(crate) const PARK_DIRTY_ENABLED_KEY: &str = "checkout_park.dirty_enabled";
/// The fingerprint of the note left for a parked session.
pub(crate) const PARK_NOTE_FINGERPRINT: &str = "checkout-parked";

/// The explicit discard of a dirty park's unsaved work, allowed by
/// [`Broker::guard_dirty_parked_close`] and recorded only once the close or
/// cleanup that it allowed has succeeded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DirtyParkDiscard {
    head: String,
    reason: String,
}

/// What was recorded when a checkout was parked.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ParkedCheckout {
    pub branch: String,
    /// The commit the checkout, the branch and the remote branch shared.
    pub head: String,
    /// The checkout's path, where a restore recreates it.
    pub path: String,
    pub parked_at_ms: i64,
    /// The envelope commit of the snapshot taken for the park, recorded only
    /// when the checkout held unsaved work (its snapshot held more than its
    /// HEAD, or that HEAD was not on the session branch): where that work is.
    /// `None` for a clean park, and for a record made before parks took a
    /// snapshot (clean by construction).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
}

/// What one park pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ParkReport {
    pub examined: usize,
    pub parked: usize,
    /// Of `parked`, checkouts that held unsaved work.
    pub parked_dirty: usize,
    /// Checkouts holding unsaved work that report-only mode kept.
    pub would_park_dirty: usize,
    /// Sessions skipped: a lasting refusal still backing off.
    pub skipped_backoff: usize,
    /// Refusals by reason code.
    pub refused: BTreeMap<&'static str, usize>,
    /// Candidates were left for the next pass (cap or deadline).
    pub more_remaining: bool,
}

/// Why a session's checkout is not parked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParkRefusal {
    NotStale,
    HolderUnknown,
    CheckoutMissing,
    NotOwned,
    OperationRunning,
    OperationUnknown,
    GateRunning,
    GatesUnknown,
    StartReserved,
    OpenSession,
    ProcessUsingCheckout,
    ProcessUseUnknown,
    /// An unexpired explicit lease holds the session before its idle window.
    ExplicitLease,
    /// The checkout holds unsaved work and the session is not yet idle long
    /// enough, or its files moved within that time.
    DirtyNotIdle,
    /// Report-only: the checkout holds unsaved work and
    /// [`PARK_DIRTY_ENABLED_KEY`] is off.
    WouldParkDirty,
    SnapshotNestedRepository,
    SnapshotIndexFlags,
    SnapshotSubmoduleUnsaved,
    SnapshotTooLarge,
    SnapshotEnvironmentDenied,
    /// Any other snapshot failure (time, Git, I/O, an unborn HEAD): nothing
    /// is removed that the snapshot does not hold.
    SnapshotFailed,
    /// The snapshot ran out of its whole fresh budget ([`PARK_SNAPSHOT_BUDGET`]):
    /// the checkout is too slow to snapshot, and examining it first on every
    /// run would stall the lane behind it, so it is backed off like a lasting
    /// refusal (the refused map, [`PARK_REFUSAL_BACKOFF_MS`]) and the pass
    /// goes on to the next candidate.
    SnapshotDeadline,
    /// The parked-record map is full of records of dirty parks, which are
    /// never evicted: no new park is recorded.
    RecordsFull,
    NotExamined,
    LifecycleBusy,
    Changed,
    /// A lock on the checkout is held right now (a live producer, or
    /// the protocol or the lock could not be read): transient.
    CheckoutBusy,
    /// The checkout's artifact-use lock is free but producer markers remain
    /// that are not proved gone: lasting, backed off like the other lasting
    /// refusals (the refused map), which clears when the session's activity
    /// moves.
    CheckoutUnknownProducer,
    TrashRefused,
    WorktreeState,
}

impl ParkRefusal {
    /// The reason code, as shown in reports.
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::NotStale => "not_stale",
            Self::HolderUnknown => "holder_unknown",
            Self::CheckoutMissing => "checkout_missing",
            Self::NotOwned => "not_owned",
            Self::OperationRunning => "operation_running",
            Self::OperationUnknown => "operation_unknown",
            Self::GateRunning => "gate_running",
            Self::GatesUnknown => "gates_unknown",
            Self::StartReserved => "start_reserved",
            Self::OpenSession => "open_session",
            Self::ProcessUsingCheckout => "process_using_checkout",
            Self::ProcessUseUnknown => "process_use_unknown",
            Self::ExplicitLease => "explicit_lease",
            Self::DirtyNotIdle => "dirty_not_idle",
            Self::WouldParkDirty => "would_park_dirty",
            Self::SnapshotNestedRepository => "nested_repository",
            Self::SnapshotIndexFlags => "index_flags",
            Self::SnapshotSubmoduleUnsaved => "submodule_unsaved",
            Self::SnapshotTooLarge => "too_large",
            Self::SnapshotEnvironmentDenied => "environment_denied",
            Self::SnapshotFailed => "snapshot_failed",
            Self::SnapshotDeadline => "snapshot_deadline",
            Self::RecordsFull => "records_full",
            Self::NotExamined => "not_examined",
            Self::LifecycleBusy => "lifecycle_busy",
            Self::Changed => "changed",
            Self::CheckoutBusy => "checkout_busy",
            Self::CheckoutUnknownProducer => "checkout_unknown_producer",
            Self::TrashRefused => "trash_refused",
            Self::WorktreeState => "worktree_state",
        }
    }

    /// The counter one refusal for this reason adds.
    pub(crate) const fn counter(self) -> &'static str {
        match self {
            Self::NotStale => "checkout_park_refused_not_stale",
            Self::HolderUnknown => "checkout_park_refused_holder_unknown",
            Self::CheckoutMissing => "checkout_park_refused_checkout_missing",
            Self::NotOwned => "checkout_park_refused_not_owned",
            Self::OperationRunning => "checkout_park_refused_operation_running",
            Self::OperationUnknown => "checkout_park_refused_operation_unknown",
            Self::GateRunning => "checkout_park_refused_gate_running",
            Self::GatesUnknown => "checkout_park_refused_gates_unknown",
            Self::StartReserved => "checkout_park_refused_start_reserved",
            Self::OpenSession => "checkout_park_refused_open_session",
            Self::ProcessUsingCheckout => "checkout_park_refused_process_using_checkout",
            Self::ProcessUseUnknown => "checkout_park_refused_process_use_unknown",
            Self::ExplicitLease => "checkout_park_refused_explicit_lease",
            Self::DirtyNotIdle => "checkout_park_refused_dirty_not_idle",
            Self::WouldParkDirty => "checkout_park_refused_would_park_dirty",
            Self::SnapshotNestedRepository => "checkout_park_refused_nested_repository",
            Self::SnapshotIndexFlags => "checkout_park_refused_index_flags",
            Self::SnapshotSubmoduleUnsaved => "checkout_park_refused_submodule_unsaved",
            Self::SnapshotTooLarge => "checkout_park_refused_too_large",
            Self::SnapshotEnvironmentDenied => "checkout_park_refused_environment_denied",
            Self::SnapshotFailed => "checkout_park_refused_snapshot_failed",
            Self::SnapshotDeadline => "checkout_park_refused_snapshot_deadline",
            Self::RecordsFull => "checkout_park_refused_records_full",
            Self::NotExamined => "checkout_park_refused_not_examined",
            Self::LifecycleBusy => "checkout_park_refused_lifecycle_busy",
            Self::Changed => "checkout_park_refused_changed",
            Self::CheckoutBusy => "checkout_park_refused_checkout_busy",
            Self::CheckoutUnknownProducer => "checkout_park_refused_checkout_unknown_producer",
            Self::TrashRefused => "checkout_park_refused_trash_refused",
            Self::WorktreeState => "checkout_park_refused_worktree_state",
        }
    }

    /// The counter a hard stop adds besides its refusal counter: something
    /// in or around the checkout that no deadline, switch or age overrides.
    pub(crate) const fn hard_stop_counter(self) -> Option<&'static str> {
        Some(match self {
            Self::ProcessUsingCheckout => "checkout_park_hard_stop_process_using_checkout",
            Self::ProcessUseUnknown => "checkout_park_hard_stop_process_use_unknown",
            Self::CheckoutBusy => "checkout_park_hard_stop_checkout_busy",
            Self::CheckoutUnknownProducer => "checkout_park_hard_stop_checkout_unknown_producer",
            Self::SnapshotNestedRepository => "checkout_park_hard_stop_nested_repository",
            Self::SnapshotIndexFlags => "checkout_park_hard_stop_index_flags",
            Self::SnapshotSubmoduleUnsaved => "checkout_park_hard_stop_submodule_unsaved",
            Self::SnapshotTooLarge => "checkout_park_hard_stop_too_large",
            Self::SnapshotEnvironmentDenied => "checkout_park_hard_stop_environment_denied",
            Self::SnapshotFailed => "checkout_park_hard_stop_snapshot_failed",
            Self::SnapshotDeadline => "checkout_park_hard_stop_snapshot_deadline",
            _ => return None,
        })
    }

    /// A refusal that outlasts a pass and is not asked again for
    /// [`PARK_REFUSAL_BACKOFF_MS`] unless the session's activity moves;
    /// every other refusal is judged again at the next pass.
    const fn lasting(self) -> bool {
        matches!(
            self,
            Self::NotOwned
                | Self::CheckoutMissing
                | Self::WorktreeState
                | Self::DirtyNotIdle
                | Self::WouldParkDirty
                | Self::SnapshotNestedRepository
                | Self::SnapshotIndexFlags
                | Self::SnapshotSubmoduleUnsaved
                | Self::SnapshotTooLarge
                | Self::SnapshotDeadline
                | Self::CheckoutUnknownProducer
        )
    }

    /// The refusal a failed snapshot is.
    fn from_snapshot(error: &super::snapshot::SnapshotError) -> Self {
        match error.cause() {
            "nested_repository" => Self::SnapshotNestedRepository,
            "index_flags" => Self::SnapshotIndexFlags,
            "submodule_unsaved" => Self::SnapshotSubmoduleUnsaved,
            "too_large" => Self::SnapshotTooLarge,
            "environment_denied" => Self::SnapshotEnvironmentDenied,
            "deadline" if !neutered(ParkCheck::DeadlineBackoff) => Self::SnapshotDeadline,
            _ => Self::SnapshotFailed,
        }
    }
}

/// One check of the rule that a test can skip.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParkCheck {
    Stale,
    Operation,
    ProcessUse,
    IdleActivity,
    ExplicitLease,
    WorktreeState,
    AcceptExisting,
    BranchCleanup,
    IdentityProof,
    MoveBudget,
    ClaimTreeRecheck,
    SnapshotBudget,
    DeadlineBackoff,
}

#[cfg(test)]
thread_local! {
    /// Test seam: make the park verdict's operation lookup fail.
    static OPERATION_LOOKUP_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Test seam: the budget of every park snapshot on this thread, in order.
    static SNAPSHOT_BUDGET_GRANTED: std::cell::RefCell<Vec<Duration>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Test seam: treat every park snapshot as having outrun the pass's share.
    /// Test seam: the next park snapshot fails on its deadline.
    static SNAPSHOT_FAILS_DEADLINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SNAPSHOT_OVERRAN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static NEUTERED: std::cell::RefCell<Vec<ParkCheck>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Skip every check in `checks` on this thread until cleared (tests only).
#[cfg(test)]
pub(crate) fn neuter_for_test(checks: &[ParkCheck]) {
    NEUTERED.with(|neutered| *neutered.borrow_mut() = checks.to_vec());
}

#[cfg(test)]
fn neutered(check: ParkCheck) -> bool {
    NEUTERED.with(|neutered| neutered.borrow().contains(&check))
}

#[cfg(not(test))]
#[allow(dead_code)]
#[derive(Clone, Copy)]
enum ParkCheck {
    Stale,
    Operation,
    ProcessUse,
    IdleActivity,
    ExplicitLease,
    WorktreeState,
    AcceptExisting,
    BranchCleanup,
    IdentityProof,
    MoveBudget,
    ClaimTreeRecheck,
    SnapshotBudget,
    DeadlineBackoff,
}

#[cfg(not(test))]
const fn neutered(_check: ParkCheck) -> bool {
    false
}

/// What a judgement proved, and then what the snapshot holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParkPlan {
    /// The checkout's HEAD; once the snapshot is taken, the snapshot's.
    pub head: String,
    pub worktree: PathBuf,
    /// The session may have unsaved work parked: stale or idle for
    /// [`PARK_IDLE_AFTER_MS`], and its files quiet that long.
    pub idle_quiet: bool,
    /// The snapshot's envelope and `working_tree_hash` once it is taken.
    pub snapshot: Option<(String, String)>,
    /// The snapshot holds more than its HEAD, or the HEAD is off the branch.
    pub dirty: bool,
}

/// A restored checkout, for the command's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParkRestore {
    pub path: PathBuf,
    pub head: String,
    /// What the checkout was recreated from.
    pub source: &'static str,
    /// The command that rebuilds the dependencies a restore never brings
    /// back, when the repository declares a preparation.
    pub next_action: Option<String>,
    /// The restore from the snapshot, when the park held unsaved work: its
    /// status and next step are the retired checkout's (`restore.snapshot`).
    pub snapshot: Option<super::retire::CheckoutRestored>,
}

impl ParkRestore {
    /// The lines printed after a restore.
    pub(crate) fn lines(&self, session_id: i64) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(snapshot) = &self.snapshot {
            // The snapshot's own warnings (conflicts, a moved base, commits
            // off the branch) come first; its closing and dependency lines
            // are replaced by ours.
            lines.extend(snapshot.lines().into_iter().filter(|line| {
                !line.starts_with("Restored the checkout at ")
                    && !line.starts_with("Dependencies are not restored")
            }));
        }
        lines.push(format!(
            "Restored the parked checkout of session {session_id} at {} from {} (HEAD {}).",
            self.path.display(),
            self.source,
            self.head
        ));
        if let Some(next) = &self.next_action {
            lines.push(format!(
                "Dependencies are not restored; prepare the session again before building or testing: {next}"
            ));
        }
        lines
    }
}

/// Commands that write in the session's checkout: for an open parked
/// session they recreate it first. Reads (`status`, `readiness`, `doctor`)
/// show the parked state and the command that restores, and `finish`, `close`
/// and `cleanup` close a parked session without a checkout.
pub(crate) fn command_restores_parked_checkout(subcommand: &str) -> bool {
    matches!(
        subcommand,
        "push"
            | "submit"
            | "exec"
            | "prepare"
            | "advance"
            | "sync"
            | "commit"
            | "git"
            | "gh"
            | "gates"
    )
}

/// The command that restores a parked session's checkout for a repository
/// that declares a preparation: it restores, then prepares.
fn restore_and_prepare_command(session_id: i64) -> String {
    crate::preparation::prepare_command(session_id)
}

/// The harmless write command that restores a parked session's checkout for
/// a repository that declares no preparation.
fn restore_only_command(session_id: i64) -> String {
    format!("aethyme broker advanced exec --session {session_id} -- true")
}

/// The parked record of `session_id`, read from `store` (a snapshot is
/// enough).
pub(crate) fn parked_checkout_in(
    store: &crate::BrokerStore,
    session_id: i64,
) -> Option<ParkedCheckout> {
    store
        .meta_get(CHECKOUT_PARKED_KEY)
        .ok()
        .flatten()
        .and_then(|value| serde_json::from_str::<BTreeMap<i64, ParkedCheckout>>(&value).ok())
        .and_then(|mut parked| parked.remove(&session_id))
}

/// The sessions whose checkout is recorded as parked, read from `store`.
/// `None` when the record cannot be read or parsed: the caller then treats
/// no session as parked.
pub(crate) fn parked_session_ids_in(
    store: &crate::BrokerStore,
) -> Option<std::collections::BTreeSet<i64>> {
    let value = store.meta_get(CHECKOUT_PARKED_KEY).ok()?;
    let Some(value) = value else {
        return Some(std::collections::BTreeSet::new());
    };
    serde_json::from_str::<BTreeMap<i64, ParkedCheckout>>(&value)
        .ok()
        .map(|parked| parked.into_keys().collect())
}

/// Record `record` for `session_id` in `stored`, keeping at most `max`
/// records: the lowest-id clean record goes first, and a record of a park
/// that held unsaved work is never evicted. `false` (nothing inserted) when
/// the map is full of such records.
fn insert_parked_bounded(
    stored: &mut BTreeMap<i64, ParkedCheckout>,
    session_id: i64,
    record: ParkedCheckout,
    max: usize,
) -> bool {
    if !stored.contains_key(&session_id) && stored.len() >= max {
        let Some(evict) = stored
            .iter()
            .find(|(_, parked)| parked.snapshot.is_none())
            .map(|(id, _)| *id)
        else {
            return false;
        };
        stored.remove(&evict);
    }
    stored.insert(session_id, record);
    true
}

impl Broker {
    /// The parked record of `session_id`, if its checkout is parked.
    pub(crate) fn parked_checkout(&self, session_id: i64) -> Option<ParkedCheckout> {
        parked_checkout_in(self.store_ref(), session_id)
    }

    /// Whether `session`'s parked checkout held work Git does not name: its
    /// snapshot held more than its HEAD (staged, unstaged or untracked
    /// files, an operation in progress), or that HEAD was not on the session
    /// branch. Decided when the checkout was parked and recorded with it
    /// (`ParkedCheckout::snapshot`), so a branch that moves later cannot turn
    /// a clean park into one, nor the reverse. `false` for a session that is
    /// not parked.
    pub(crate) fn parked_holds_unsaved_work(&self, session: &Session) -> bool {
        self.parked_checkout(session.id)
            .is_some_and(|parked| parked.snapshot.is_some())
    }

    /// The commit a parked session's checkout was parked at, while its
    /// checkout is absent and the kept branch still holds that commit: the
    /// auto-close lanes judge a parked session by it instead of by a
    /// checkout's HEAD. `None` for any other session, and for a parked
    /// session that held unsaved work: it has no clean checkout to judge,
    /// so no lane may take it for one.
    pub(crate) fn parked_head(&self, session: &Session) -> Option<String> {
        if !std::fs::symlink_metadata(&session.worktree_path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            return None;
        }
        let parked = self.parked_checkout(session.id)?;
        if parked.snapshot.is_some() {
            return None;
        }
        let tip = self
            .repo_handle()
            .resolve_ref(&format!("refs/heads/{}", parked.branch))?;
        (parked.path == session.worktree_path
            && parked.branch == session.branch
            && tip == parked.head)
            .then_some(parked.head)
    }

    /// Of `sessions`, those [`Self::parked_head`] would answer for, judged
    /// by branch tips the caller already listed: the parked records are read
    /// once and no Git runs, so a queue can ask for every session it holds.
    pub(crate) fn cleanly_parked_among<'a>(
        &self,
        sessions: impl Iterator<Item = &'a Session>,
        tips: &BTreeMap<String, String>,
    ) -> std::collections::BTreeSet<i64> {
        let parked = self
            .store_ref()
            .meta_get(CHECKOUT_PARKED_KEY)
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str::<BTreeMap<i64, ParkedCheckout>>(&value).ok())
            .unwrap_or_default();
        sessions
            .filter(|session| {
                parked.get(&session.id).is_some_and(|parked| {
                    parked.snapshot.is_none()
                        && parked.path == session.worktree_path
                        && parked.branch == session.branch
                        && tips.get(&format!("refs/heads/{}", parked.branch)) == Some(&parked.head)
                        && std::fs::symlink_metadata(&session.worktree_path)
                            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                })
            })
            .map(|session| session.id)
            .collect()
    }

    /// Park `session_id` as the pass would, without its judgement: record
    /// the commit the kept branch holds and remove the checkout (tests only).
    #[cfg(test)]
    pub(crate) fn park_for_test(&mut self, session_id: i64) {
        let session = self.store_ref().session(session_id).unwrap();
        let head = self
            .repo_handle()
            .resolve_ref(&format!("refs/heads/{}", session.branch))
            .expect("the session branch exists");
        let record = ParkedCheckout {
            branch: session.branch.clone(),
            head,
            path: session.worktree_path.clone(),
            parked_at_ms: crate::clock::epoch_ms(),
            snapshot: None,
        };
        self.update_meta_json(
            CHECKOUT_PARKED_KEY,
            |stored: &mut BTreeMap<i64, ParkedCheckout>| {
                insert_parked_bounded(stored, session_id, record.clone(), PARK_MEMO_MAX);
            },
        )
        .unwrap();
        self.repo
            .worktree_remove_registered(Path::new(&session.worktree_path), true)
            .unwrap();
    }

    /// [`Self::park_for_test`] for a checkout holding unsaved work: the
    /// snapshot is taken and recorded as a dirty park records it (tests only).
    #[cfg(test)]
    pub(crate) fn park_dirty_for_test(&mut self, session_id: i64) {
        let session = self.store_ref().session(session_id).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        let snapshot = self
            .snapshot_for_retirement_within(&session, &worktree, Duration::from_secs(60))
            .expect("the checkout can be snapshotted");
        let record = ParkedCheckout {
            branch: session.branch.clone(),
            head: snapshot.head,
            path: session.worktree_path.clone(),
            parked_at_ms: crate::clock::epoch_ms(),
            snapshot: Some(snapshot.envelope),
        };
        self.update_meta_json(
            CHECKOUT_PARKED_KEY,
            |stored: &mut BTreeMap<i64, ParkedCheckout>| {
                insert_parked_bounded(stored, session_id, record.clone(), PARK_MEMO_MAX);
            },
        )
        .unwrap();
        self.repo
            .worktree_remove_registered(&worktree, true)
            .unwrap();
    }

    /// The command that restores `session_id`'s parked checkout: the prepare
    /// command when the repository declares a preparation (the restore marks
    /// it stale), otherwise a no-op `exec`, which does not depend on one.
    pub(crate) fn parked_restore_command(&self, session_id: i64) -> String {
        match crate::preparation::load_config(self.main_root()) {
            Ok(Some(_)) => restore_and_prepare_command(session_id),
            _ => restore_only_command(session_id),
        }
    }

    /// Whether a checkout holding unsaved work is parked (and not only
    /// counted): [`PARK_DIRTY_ENABLED_KEY`], else [`PARK_DIRTY_ENABLED_DEFAULT`].
    pub(crate) fn park_dirty_enabled(&self) -> bool {
        match self.store_ref().meta_get(PARK_DIRTY_ENABLED_KEY) {
            Ok(Some(value)) => match value.trim() {
                "true" => true,
                "false" => false,
                _ => PARK_DIRTY_ENABLED_DEFAULT,
            },
            _ => PARK_DIRTY_ENABLED_DEFAULT,
        }
    }

    /// Record the discard that [`Self::guard_dirty_parked_close`] allowed, now
    /// that the close or cleanup it allowed has succeeded. A close that failed
    /// records nothing: the work is still in the snapshot.
    pub(crate) fn record_dirty_park_discard(
        &mut self,
        session: &Session,
        discard: Option<DirtyParkDiscard>,
    ) -> Result<(), BrokerOpError> {
        let Some(discard) = discard else {
            return Ok(());
        };
        self.record_abandoned_unpushed(session, &discard.head, 0, &discard.reason)?;
        crate::phase_telemetry::add("checkout_park_close_discarded_unsaved", Duration::ZERO);
        Ok(())
    }

    /// `finish`, `close` and `cleanup` of a session parked with unsaved work:
    /// the checkout is absent, so nothing would stop them closing a session
    /// whose only copy of its edits is the snapshot. Without `discard` this
    /// refuses as a present dirty checkout does, naming the snapshot ref and
    /// the commands that bring the work back; with it (`--abandon --reason`,
    /// `cleanup --force`) the discard is recorded and the ref is left to its
    /// 30-day expiry after the close. `Ok(None)` for any session not parked
    /// dirty or closed without a discard; with one, the discard to record
    /// through [`Self::record_dirty_park_discard`] once the close succeeds.
    pub(crate) fn guard_dirty_parked_close(
        &self,
        session: &Session,
        discard: Option<&str>,
    ) -> Result<Option<DirtyParkDiscard>, BrokerOpError> {
        if !self.parked_holds_unsaved_work(session) {
            return Ok(None);
        }
        let snapshot = super::snapshot::snapshot_ref(session.id);
        let Some(reason) = discard else {
            crate::phase_telemetry::add("checkout_park_close_refused_unsaved", Duration::ZERO);
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: format!(
                    "worktree has uncommitted changes: they are parked in {snapshot} (the checkout was removed); \
                     restore them with `{}` or `aethyme broker start --reuse`, then commit them, or discard them \
                     explicitly with --abandon --reason \"<why>\" (cleanup: --force)",
                    self.parked_restore_command(session.id)
                ),
            });
        };
        let head = self
            .parked_checkout(session.id)
            .map_or_else(String::new, |parked| parked.head);
        Ok(Some(DirtyParkDiscard {
            head,
            reason: format!("unsaved work in {snapshot} discarded: {reason}"),
        }))
    }

    /// Every parked session.
    pub(crate) fn parked_checkouts(&self) -> BTreeMap<i64, ParkedCheckout> {
        self.meta_json(CHECKOUT_PARKED_KEY)
    }

    /// Park the checkouts of stale or idle open sessions, oldest activity
    /// first, at most `cap` parks and [`EXAMINED_PER_PASS`] examinations,
    /// until `deadline`, with the evidence of `run` (one open-file
    /// observation for the whole pass). See the module documentation for the
    /// rules.
    pub(crate) fn park_stale_checkouts(
        &mut self,
        run: &mut super::retire::RetireRun,
        deadline: Instant,
        cap: usize,
    ) -> ParkReport {
        let _span = crate::phase_telemetry::span("checkout_park_pass");
        let mut report = ParkReport::default();
        // Parking snapshots and then removes a checkout; a sandboxed process
        // cannot write the snapshot, so it parks nothing.
        if crate::sandbox_context::current_process_sandboxed() {
            self.note_sandboxed_stand_down();
            return report;
        }
        // Per failed step: how many checkouts, and the first bounded cause.
        let mut not_examined_causes: BTreeMap<&'static str, (u64, String)> = BTreeMap::new();
        let deadline = deadline.min(run.deadline());
        let now_ms = crate::clock::epoch_ms();
        let live = match self.store_ref().live_sessions() {
            Ok(sessions) => sessions,
            Err(error) => {
                crate::warn_unrecorded::<(), _>("list sessions to park", Err(error));
                return report;
            }
        };
        // A record of a session that is no longer open is dropped: a parked
        // session judged landed or abandoned closes without a checkout.
        let mut parked = self.parked_checkouts();
        if !parked.is_empty() {
            let open: std::collections::BTreeSet<i64> = live
                .iter()
                .filter(|session| session.cleanup_state == crate::SessionCleanupState::Open)
                .map(|session| session.id)
                .collect();
            let gone: Vec<i64> = parked
                .keys()
                .filter(|id| !open.contains(id))
                .copied()
                .collect();
            if !gone.is_empty() {
                crate::warn_unrecorded(
                    "drop parked records of sessions no longer open",
                    self.update_meta_json(
                        CHECKOUT_PARKED_KEY,
                        |stored: &mut BTreeMap<i64, ParkedCheckout>| {
                            for id in &gone {
                                stored.remove(id);
                            }
                        },
                    ),
                );
                for id in gone {
                    parked.remove(&id);
                    crate::phase_telemetry::add("checkout_park_record_dropped", Duration::ZERO);
                }
            }
        }
        let mut candidates: Vec<Session> = live
            .into_iter()
            .filter(|session| {
                session.cleanup_state == crate::SessionCleanupState::Open
                    && session.origin == crate::SessionOrigin::Spawned
                    && matches!(
                        session.status,
                        crate::SessionStatus::Stale | crate::SessionStatus::Idle
                    )
                    && !parked.contains_key(&session.id)
            })
            .collect();
        if candidates.is_empty() {
            crate::phase_telemetry::add("checkout_park_nothing_to_examine", Duration::ZERO);
            return report;
        }
        candidates.sort_by_key(|session| (session.last_activity_at, session.id));
        let mut refused_before: BTreeMap<i64, (i64, i64)> =
            self.meta_json(CHECKOUT_PARK_REFUSED_KEY);
        self.discard_report_only_refusals(&mut refused_before);
        let mut newly_refused: BTreeMap<i64, (i64, i64)> = BTreeMap::new();
        let mut newly_report_only: Vec<i64> = Vec::new();
        let mut cleared: Vec<i64> = Vec::new();
        let mut table: Option<Option<crate::session_holder::ProcessTable>> = None;
        for session in &candidates {
            if refused_before
                .get(&session.id)
                .is_some_and(|(activity, at)| {
                    *activity == session.last_activity_at
                        && now_ms.saturating_sub(*at) < PARK_REFUSAL_BACKOFF_MS
                })
            {
                report.skipped_backoff += 1;
                crate::phase_telemetry::add("checkout_park_skipped_backoff", Duration::ZERO);
                continue;
            }
            if report.parked >= cap
                || report.examined >= EXAMINED_PER_PASS
                || Instant::now() >= deadline
            {
                report.more_remaining = true;
                break;
            }
            report.examined += 1;
            crate::phase_telemetry::add("checkout_park_examined", Duration::ZERO);
            let checkout_deadline = deadline.min(Instant::now() + PARK_CHECKOUT_BUDGET);
            NOT_EXAMINED_CAUSE.with(|cause| cause.borrow_mut().take());
            let mut overran_share = false;
            let outcome = self.park_checkout(
                session,
                run,
                &mut table,
                checkout_deadline,
                now_ms,
                &mut overran_share,
            );
            // A snapshot that ran out of its whole budget backs the session
            // off; it must not end the pass, or the same slow checkout (first
            // by age, every run) would stall the lane.
            let deadline_failure = outcome == Err(ParkRefusal::SnapshotDeadline);
            if deadline_failure {
                crate::phase_telemetry::add(
                    "checkout_park_snapshot_deadline_backed_off",
                    Duration::ZERO,
                );
            }
            match outcome {
                Ok(dirty) => {
                    report.parked += 1;
                    if dirty {
                        report.parked_dirty += 1;
                        crate::phase_telemetry::add("checkout_park_parked_dirty", Duration::ZERO);
                    }
                    cleared.push(session.id);
                    crate::phase_telemetry::add("checkout_park_parked", Duration::ZERO);
                }
                Err(refusal) => {
                    *report.refused.entry(refusal.code()).or_default() += 1;
                    crate::phase_telemetry::add(refusal.counter(), Duration::ZERO);
                    if let Some(counter) = refusal.hard_stop_counter() {
                        crate::phase_telemetry::add(counter, Duration::ZERO);
                    }
                    if refusal == ParkRefusal::WouldParkDirty {
                        report.would_park_dirty += 1;
                        newly_report_only.push(session.id);
                    }
                    if refusal == ParkRefusal::NotExamined {
                        let (step, detail) = NOT_EXAMINED_CAUSE
                            .with(|cause| cause.borrow_mut().take())
                            .unwrap_or(("unrecorded", String::new()));
                        let entry = not_examined_causes.entry(step).or_default();
                        entry.0 += 1;
                        if entry.1.is_empty() {
                            entry.1 = detail;
                        }
                    }
                    if refusal.lasting() {
                        newly_refused.insert(session.id, (session.last_activity_at, now_ms));
                    } else {
                        cleared.push(session.id);
                    }
                    if refusal == ParkRefusal::ProcessUseUnknown {
                        report.more_remaining = true;
                        break;
                    }
                }
            }
            // At most one snapshot per pass spends the fresh budget; the
            // lane continues with the rest on its next lap.
            if overran_share && !deadline_failure {
                report.more_remaining = true;
                crate::phase_telemetry::add(
                    "checkout_park_pass_stopped_after_snapshot",
                    Duration::ZERO,
                );
                break;
            }
        }
        if !newly_refused.is_empty() || !cleared.is_empty() {
            crate::warn_unrecorded(
                "remember sessions the park pass refused",
                self.update_meta_json(
                    CHECKOUT_PARK_REFUSED_KEY,
                    |stored: &mut BTreeMap<i64, (i64, i64)>| {
                        for id in &cleared {
                            stored.remove(id);
                        }
                        stored.extend(newly_refused.iter().map(|(id, seen)| (*id, *seen)));
                        stored.retain(|_, (_, at)| {
                            now_ms.saturating_sub(*at) < 8 * PARK_REFUSAL_BACKOFF_MS
                        });
                        while stored.len() > PARK_MEMO_MAX {
                            stored.pop_first();
                        }
                    },
                ),
            );
        }
        if !newly_refused.is_empty() || !cleared.is_empty() {
            crate::warn_unrecorded(
                "remember which park refusals are report-only",
                self.update_meta_json(
                    CHECKOUT_PARK_REPORT_ONLY_KEY,
                    |stored: &mut std::collections::BTreeSet<i64>| {
                        for id in cleared.iter().chain(newly_refused.keys()) {
                            stored.remove(id);
                        }
                        stored.extend(newly_report_only.iter().copied());
                        while stored.len() > PARK_MEMO_MAX {
                            stored.pop_first();
                        }
                    },
                ),
            );
        }
        if !not_examined_causes.is_empty() {
            crate::phase_telemetry::attach(
                "checkout_park_not_examined_cause",
                serde_json::json!(
                    not_examined_causes
                        .iter()
                        .map(|(step, (count, sample))| (
                            (*step).to_string(),
                            serde_json::json!({"count": count, "sample": sample}),
                        ))
                        .collect::<serde_json::Map<_, _>>()
                ),
            );
        }
        crate::phase_telemetry::attach(
            "checkout_park",
            serde_json::json!({
                "candidates": candidates.len(),
                "examined": report.examined,
                "parked": report.parked,
                "parked_dirty": report.parked_dirty,
                "would_park_dirty": report.would_park_dirty,
                "skipped_backoff": report.skipped_backoff,
                "refused": report.refused,
                "more_remaining": report.more_remaining,
            }),
        );
        report
    }

    /// Judge, snapshot, then park, one session's checkout; whether it held
    /// unsaved work.
    fn park_checkout(
        &mut self,
        session: &Session,
        run: &mut super::retire::RetireRun,
        table: &mut Option<Option<crate::session_holder::ProcessTable>>,
        deadline: Instant,
        now_ms: i64,
        overran_share: &mut bool,
    ) -> Result<bool, ParkRefusal> {
        let _git_deadline = crate::git::limit_git_until(deadline);
        let plan = self.park_verdict(session, run, table, deadline, now_ms)?;
        let plan = self.park_snapshot_plan(session, plan, deadline, overran_share)?;
        let dirty = plan.dirty;
        self.park_move(session, &plan, run, deadline)?;
        Ok(dirty)
    }

    /// While dirty parking is on, drop the remembered `would_park_dirty`
    /// refusals from `refused` and from storage, so those sessions are judged
    /// again at once instead of after the back-off, and count each
    /// (`checkout_park_refusal_discarded_switch`).
    fn discard_report_only_refusals(&self, refused: &mut BTreeMap<i64, (i64, i64)>) {
        if !self.park_dirty_enabled() {
            return;
        }
        let report_only: std::collections::BTreeSet<i64> =
            self.meta_json(CHECKOUT_PARK_REPORT_ONLY_KEY);
        if report_only.is_empty() {
            return;
        }
        let mut discarded = 0usize;
        for id in &report_only {
            if refused.remove(id).is_some() {
                discarded += 1;
            }
        }
        crate::warn_unrecorded(
            "discard report-only park refusals",
            self.update_meta_json(
                CHECKOUT_PARK_REFUSED_KEY,
                |stored: &mut BTreeMap<i64, (i64, i64)>| {
                    stored.retain(|id, _| !report_only.contains(id));
                },
            ),
        );
        crate::warn_unrecorded(
            "forget report-only park refusals",
            self.store_ref()
                .meta_set(CHECKOUT_PARK_REPORT_ONLY_KEY, "[]"),
        );
        for _ in 0..discarded {
            crate::phase_telemetry::add("checkout_park_refusal_discarded_switch", Duration::ZERO);
        }
    }

    /// Snapshot the judged checkout, outside any claim and under its own
    /// budget ([`PARK_SNAPSHOT_BUDGET`], fresh after the verdict, like the
    /// move's 30 s), and say what the
    /// snapshot holds. Any failure is a hard stop: nothing is removed that is
    /// not held in `refs/aethyme/snapshots`. A checkout holding unsaved work
    /// (more than its HEAD, or a HEAD off the session branch) is planned only
    /// for a session idle long enough ([`ParkPlan::idle_quiet`]) and only once
    /// enforcement is on ([`PARK_DIRTY_ENABLED_KEY`]); until then
    /// report-only means no dirty checkout leaves, and it is counted
    /// (`checkout_park_would_park_dirty`).
    fn park_snapshot_plan(
        &self,
        session: &Session,
        mut plan: ParkPlan,
        deadline: Instant,
        overran_share: &mut bool,
    ) -> Result<ParkPlan, ParkRefusal> {
        // What the pass's share used to grant: a snapshot that needs more than
        // this is the one that spends the fresh budget.
        let share = super::snapshot::lap_budget(deadline);
        let budget = if neutered(ParkCheck::SnapshotBudget) {
            share
        } else {
            PARK_SNAPSHOT_BUDGET
        };
        #[cfg(test)]
        SNAPSHOT_BUDGET_GRANTED.with(|granted| granted.borrow_mut().push(budget));
        let started = Instant::now();
        let snapshot = {
            let _span = crate::phase_telemetry::span("checkout_park_snapshot");
            self.snapshot_for_retirement_within(session, &plan.worktree, budget)
        };
        // What the pass's share would have granted, and how far the snapshot
        // ran past the checkout's deadline (the extra time the fresh budget
        // bought); values, not time spent.
        crate::phase_telemetry::value("checkout_park_snapshot_pass_share", share);
        let past_deadline = Instant::now().saturating_duration_since(deadline);
        if !past_deadline.is_zero() {
            crate::phase_telemetry::value("checkout_park_snapshot_past_deadline", past_deadline);
        }
        #[cfg(test)]
        let snapshot = if SNAPSHOT_FAILS_DEADLINE.with(|fails| fails.replace(false)) {
            Err(super::snapshot::SnapshotError::Deadline)
        } else {
            snapshot
        };
        *overran_share = started.elapsed() > share;
        #[cfg(test)]
        if SNAPSHOT_OVERRAN.with(std::cell::Cell::get) {
            *overran_share = true;
        }
        let snapshot = snapshot.map_err(|error| ParkRefusal::from_snapshot(&error))?;
        if snapshot.unborn {
            return Err(ParkRefusal::SnapshotFailed);
        }
        let dirty = super::snapshot::holds_more_than_head(&plan.worktree, &snapshot)
            .unwrap_or(true)
            || self.snapshot_head_off_branch(session, &snapshot);
        if dirty {
            if !plan.idle_quiet {
                return Err(ParkRefusal::DirtyNotIdle);
            }
            if !self.park_dirty_enabled() {
                crate::phase_telemetry::add("checkout_park_would_park_dirty", Duration::ZERO);
                return Err(ParkRefusal::WouldParkDirty);
            }
        }
        plan.head = snapshot.head;
        plan.snapshot = Some((snapshot.envelope, snapshot.working_tree_hash));
        plan.dirty = dirty;
        Ok(plan)
    }

    /// The claimed half of a park, with its own Git and open-file budget
    /// ([`PARK_MOVE_BUDGET`]) instead of what the run's deadline has left. A
    /// call that still runs out of time (a Git child stopped at its limit)
    /// still refuses the move: only the budget is fresh, no check is skipped.
    pub(crate) fn park_move(
        &mut self,
        session: &Session,
        plan: &ParkPlan,
        run: &mut super::retire::RetireRun,
        deadline: Instant,
    ) -> Result<(), ParkRefusal> {
        if neutered(ParkCheck::MoveBudget) {
            return self.park_under_claim(session, plan, run, deadline);
        }
        let _span = crate::phase_telemetry::span("checkout_park_move_budget");
        let move_deadline = Instant::now() + PARK_MOVE_BUDGET;
        crate::git::without_git_deadline(|| {
            crate::git::with_git_deadline(PARK_MOVE_BUDGET, || {
                self.park_under_claim(session, plan, run, move_deadline)
            })
        })
    }

    /// [`Self::session_operations_unresolved_ignoring_dead_receipts`], with a
    /// test seam that makes the lookup fail.
    fn operations_unresolved_for_park(&self, session_id: i64) -> Result<bool, crate::BrokerError> {
        #[cfg(test)]
        if OPERATION_LOOKUP_FAILS.with(std::cell::Cell::get) {
            return Err(rusqlite::Error::InvalidQuery.into());
        }
        self.session_operations_unresolved_ignoring_dead_receipts(session_id)
    }

    /// Whether the owner of an unresolved operation of `session` may still be
    /// alive: a coordinated write whose owner pid (or recorded provider
    /// process) is not proven gone, or a recorded session pid still alive.
    /// Guarded-exec receipts record no process, so they never prove a live
    /// owner here.
    fn unresolved_operation_owner_alive(
        &self,
        session: &Session,
    ) -> Result<bool, crate::BrokerError> {
        let _span = crate::phase_telemetry::span("checkout_park_operation_owner");
        if session.pid.is_some_and(crate::broker::session_pid_alive) {
            return Ok(true);
        }
        Ok(self
            .store_ref()
            .unresolved_write_operations(session.id)?
            .iter()
            .any(|operation| !crate::operations::operation_owner_proven_gone(operation)))
    }

    /// Whether `session`'s checkout may be parked now, without changing
    /// anything: the proofs of the module documentation, cheapest first. What
    /// the checkout holds is the snapshot's to say (taken next, by
    /// [`Self::park_checkout`]); the verdict only proves nothing is using it.
    pub(crate) fn park_verdict(
        &self,
        session: &Session,
        run: &mut super::retire::RetireRun,
        table: &mut Option<Option<crate::session_holder::ProcessTable>>,
        deadline: Instant,
        now_ms: i64,
    ) -> Result<ParkPlan, ParkRefusal> {
        let _span = crate::phase_telemetry::span("checkout_park_verdict");
        let idle_by_age = matches!(
            session.status,
            crate::SessionStatus::Stale | crate::SessionStatus::Idle
        ) && now_ms.saturating_sub(session.last_activity_at)
            >= PARK_IDLE_AFTER_MS;
        if !neutered(ParkCheck::Stale)
            && !matches!(
                session.status,
                crate::SessionStatus::Stale | crate::SessionStatus::Idle
            )
        {
            return Err(ParkRefusal::NotStale);
        }
        // Idle for the whole window: a holder still alive elsewhere does not
        // block (only a process in the checkout does, below). Before it: the
        // recorded stale status, with the holder gone past the stale grace.
        if !neutered(ParkCheck::Stale) && !idle_by_age {
            if session.status != crate::SessionStatus::Stale {
                return Err(ParkRefusal::NotStale);
            }
            let table = table.get_or_insert_with(crate::session_holder::ProcessTable::snapshot);
            let Some(table) = table.as_ref() else {
                return Err(ParkRefusal::HolderUnknown);
            };
            let (observation, pid) = crate::lease_liveness::observe_holder(
                self.store_ref(),
                session.id,
                Some(table),
                now_ms,
            )
            .map_err(|_| ParkRefusal::HolderUnknown)?;
            let (liveness, evidence) = crate::lease_liveness::classify(
                false,
                &observation,
                pid,
                session.last_activity_at,
                now_ms,
                crate::lease_liveness::LeaseLivenessPolicy::load(self.main_root()),
            );
            if liveness != crate::lease_liveness::LeaseLiveness::Stale || evidence.holds {
                return Err(ParkRefusal::NotStale);
            }
        }
        let worktree = PathBuf::from(&session.worktree_path);
        match std::fs::symlink_metadata(&worktree) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            _ => return Err(ParkRefusal::CheckoutMissing),
        }
        // An unexpired explicit lease keeps its session's checkout until the
        // idle window has passed; parking never releases it.
        if !idle_by_age && !neutered(ParkCheck::ExplicitLease) {
            match self
                .store_ref()
                .unreleased_unexpired_leases_for_sessions_at(&[session.id], now_ms)
            {
                Ok(leases) => {
                    if leases
                        .iter()
                        .any(|lease| lease.kind == crate::types::LeaseKind::Explicit)
                    {
                        return Err(ParkRefusal::ExplicitLease);
                    }
                }
                Err(error) => return Err(not_examined("leases", &error)),
            }
        }
        if self.trash_pool_for(session, &worktree).is_none() {
            return Err(ParkRefusal::NotOwned);
        }
        if !neutered(ParkCheck::WorktreeState) && has_per_worktree_state(&worktree) {
            return Err(ParkRefusal::WorktreeState);
        }
        if !neutered(ParkCheck::Operation) {
            // An operation record carries no checkout data that parking
            // would lose: the session, its branch, its records and the
            // snapshot ref all stay. Idle for the whole window, an
            // unresolved or unknown result is overridden (as retirement's
            // 3-day deadline does) unless the record's owner is still alive:
            // `last_activity_at` moves only with agent-hook activity, so a
            // command queued behind a lock can outlive the window. Before
            // the window it still refuses. The process-use, gate,
            // worktree-state and snapshot checks run regardless.
            match self.operations_unresolved_for_park(session.id) {
                Ok(false) => {}
                Ok(true) if idle_by_age => match self.unresolved_operation_owner_alive(session) {
                    Ok(false) => crate::phase_telemetry::add(
                        "checkout_park_operation_unresolved_overridden",
                        Duration::ZERO,
                    ),
                    Ok(true) => {
                        crate::phase_telemetry::add(
                            "checkout_park_operation_owner_alive_kept",
                            Duration::ZERO,
                        );
                        return Err(ParkRefusal::OperationRunning);
                    }
                    Err(_) => return Err(ParkRefusal::OperationUnknown),
                },
                Ok(true) => return Err(ParkRefusal::OperationRunning),
                Err(_) if idle_by_age => crate::phase_telemetry::add(
                    "checkout_park_operation_unknown_overridden",
                    Duration::ZERO,
                ),
                Err(_) => return Err(ParkRefusal::OperationUnknown),
            }
        }
        match crate::gates::checked_running_session_gates_until(
            self.main_root(),
            session.id,
            || Instant::now() >= deadline,
            256,
        ) {
            Some(gates) if gates.is_empty() => {}
            Some(_) => return Err(ParkRefusal::GateRunning),
            None => return Err(ParkRefusal::GatesUnknown),
        }
        if crate::start_reservation::path_is_reserved(self.main_root(), &worktree) {
            return Err(ParkRefusal::StartReserved);
        }
        if run.open_session_keep(session.id, &worktree).is_some() {
            return Err(ParkRefusal::OpenSession);
        }
        if !neutered(ParkCheck::ProcessUse) {
            let snapshot = run
                .process_use()
                .map_err(|_| ParkRefusal::ProcessUseUnknown)?;
            if crate::reclaim::open_file_snapshot_blocker_for_worktree(&snapshot, &worktree)
                .is_some()
            {
                return Err(ParkRefusal::ProcessUsingCheckout);
            }
        }
        let checkout = crate::git::GitRepo::discover(&worktree)
            .map_err(|error| not_examined("discover", &error))?;
        let head = checkout
            .head_commit()
            .map_err(|error| not_examined("head_commit", &error))?;
        // Someone working by absolute paths leaves no session activity but
        // does leave a reflog entry, a changed file or a new `HEAD`: unsaved
        // work is parked only when none of that is within the window.
        let idle_quiet = idle_by_age && {
            let since = std::time::SystemTime::now()
                .checked_sub(Duration::from_millis(
                    u64::try_from(PARK_IDLE_AFTER_MS).unwrap_or(0),
                ))
                .unwrap_or(std::time::UNIX_EPOCH);
            neutered(ParkCheck::IdleActivity)
                || super::strip_idle::recent_file_activity(&worktree, since, deadline).is_none()
        };
        // Before the snapshot, which costs seconds: a checkout that is busy or
        // holds unproven producer markers is refused now and the lock let go
        // at once. The check under the claim stays.
        drop(Self::park_checkout_use_gate(
            self.main_root(),
            &worktree,
            false,
        )?);
        Ok(ParkPlan {
            head,
            worktree,
            idle_quiet,
            snapshot: None,
            dirty: false,
        })
    }

    /// Try the checkout's artifact-use lock exclusively, past the markers of
    /// producers proved gone and past a leaked `pre_dispatch` marker quiet for
    /// the whole park idle window ([`PARK_IDLE_AFTER_MS`]); markers are never
    /// removed. A lock held right now is [`ParkRefusal::CheckoutBusy`]; markers
    /// not proved gone are [`ParkRefusal::CheckoutUnknownProducer`]. A failure
    /// to read the lock or its markers stays transient `CheckoutBusy` but is
    /// counted apart (`checkout_park_checkout_busy_error`). `under_claim`
    /// picks the span and is the only call that counts the passed markers, so
    /// one leaked marker counts once per park.
    fn park_checkout_use_gate(
        primary_root: &Path,
        worktree: &Path,
        under_claim: bool,
    ) -> Result<crate::file_lock::artifact_use::ArtifactUseReclaimer, ParkRefusal> {
        use crate::file_lock::artifact_use::{ArtifactUseReclaimBlock, ArtifactUseReclaimTry};
        let _span = crate::phase_telemetry::span(if under_claim {
            "checkout_park_artifact_use_claim"
        } else {
            "checkout_park_artifact_use_precheck"
        });
        let quiet = Duration::from_millis(u64::try_from(PARK_IDLE_AFTER_MS).unwrap_or(0));
        let (attempt, _exited, pre_dispatch) =
            crate::file_lock::artifact_use::try_artifact_use_reclaimer_past_leaked_producers(
                primary_root,
                worktree,
                quiet,
            )
            .map_err(|_| {
                crate::phase_telemetry::add("checkout_park_checkout_busy_error", Duration::ZERO);
                ParkRefusal::CheckoutBusy
            })?;
        for _ in 0..(if under_claim { pre_dispatch } else { 0 }) {
            crate::phase_telemetry::add(
                "checkout_park_artifact_use_pre_dispatch_passed",
                Duration::ZERO,
            );
        }
        match attempt {
            ArtifactUseReclaimTry::Acquired(lock) => Ok(lock),
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::UnknownProducer { .. }) => {
                Err(ParkRefusal::CheckoutUnknownProducer)
            }
            ArtifactUseReclaimTry::Blocked(_) => Err(ParkRefusal::CheckoutBusy),
        }
    }

    /// Under the lifecycle claim: re-check what may have changed since the
    /// judgement, record the parked state, then move the checkout into the
    /// trash. The record is rolled back if the checkout did not move.
    fn park_under_claim(
        &mut self,
        session: &Session,
        plan: &ParkPlan,
        run: &mut super::retire::RetireRun,
        deadline: Instant,
    ) -> Result<(), ParkRefusal> {
        let worktree = &plan.worktree;
        let _claim = match self.try_claim_worktree_lifecycle("retire") {
            Ok(Some(claim)) => claim,
            Ok(None) | Err(_) => return Err(ParkRefusal::LifecycleBusy),
        };
        match self.store_ref().session(session.id) {
            Ok(current)
                if current.cleanup_state == crate::SessionCleanupState::Open
                    && current.worktree_path == session.worktree_path
                    && current.last_activity_at == session.last_activity_at => {}
            _ => return Err(ParkRefusal::Changed),
        }
        if crate::start_reservation::path_is_reserved(self.main_root(), worktree) {
            return Err(ParkRefusal::StartReserved);
        }
        // `submit prepare` holds this lock shared while it writes; busy means
        // a preparation (or a guarded command) is running in the checkout.
        let _checkout_lock = Self::park_checkout_use_gate(self.main_root(), worktree, true)?;
        if !neutered(ParkCheck::ProcessUse)
            && run
                .process_use_age()
                .is_none_or(|age| age > super::strip_idle::PROCESS_USE_FRESH_FOR)
        {
            let fresh = crate::session_holder::retirement_run_process_use_snapshot(
                deadline.saturating_duration_since(Instant::now()),
            );
            match fresh {
                crate::reclaim::OpenFileSnapshot::Complete(_) => {
                    if crate::reclaim::open_file_snapshot_blocker_for_worktree(&fresh, worktree)
                        .is_some()
                    {
                        return Err(ParkRefusal::ProcessUsingCheckout);
                    }
                }
                crate::reclaim::OpenFileSnapshot::Incomplete { .. } => {
                    return Err(ParkRefusal::ProcessUseUnknown);
                }
            }
        }
        // The same commit still, and still the tree the snapshot holds: a
        // change since (a process wrote, a commit landed) keeps the checkout
        // for now, and the next pass snapshots the new state outside the claim.
        let head_now = crate::git::GitRepo::discover(worktree)
            .ok()
            .and_then(|checkout| checkout.head_commit().ok());
        if head_now.as_deref() != Some(plan.head.as_str()) {
            return Err(ParkRefusal::Changed);
        }
        let Some((envelope, tree_hash)) = plan.snapshot.as_ref() else {
            return Err(not_examined("snapshot", &"the park has no snapshot"));
        };
        if !neutered(ParkCheck::ClaimTreeRecheck) {
            match super::snapshot::checkout_matches_snapshot(worktree, envelope, tree_hash) {
                Ok(true) => {}
                Ok(false) => return Err(ParkRefusal::Changed),
                Err(error) => return Err(not_examined("claim_tree_hash", &error)),
            }
        }
        let record = ParkedCheckout {
            branch: session.branch.clone(),
            head: plan.head.clone(),
            path: session.worktree_path.clone(),
            parked_at_ms: crate::clock::epoch_ms(),
            snapshot: plan.dirty.then(|| envelope.clone()),
        };
        let id = session.id;
        // A record of a dirty park is the only pointer to its snapshot: when
        // the map is full of them no new park is recorded (and so none made).
        let mut recorded = true;
        crate::warn_unrecorded(
            "record the parked checkout",
            self.update_meta_json(
                CHECKOUT_PARKED_KEY,
                |stored: &mut BTreeMap<i64, ParkedCheckout>| {
                    recorded = insert_parked_bounded(stored, id, record.clone(), PARK_MEMO_MAX);
                },
            ),
        );
        if !recorded {
            return Err(ParkRefusal::RecordsFull);
        }
        if self.parked_checkout(id).as_ref() != Some(&record) {
            // Without its record a parked checkout could not be restored.
            return Err(not_examined("record", &"the parked record was not stored"));
        }
        let current = self
            .store_ref()
            .session(id)
            .map_err(|_| ParkRefusal::Changed)?;
        // The reuse guard of the move decides from a recorded close time,
        // which an open session never has; the park proves the identity
        // itself, under the claim, and tells the guard so.
        let proven = neutered(ParkCheck::IdentityProof)
            || self.checkout_identity_proven(session, worktree, &plan.head);
        let moved = {
            let _span = crate::phase_telemetry::span("checkout_park_move");
            let _proven = proven.then(|| super::retire::CheckoutIdentityProvenScope::enter(id));
            // The snapshot holds the work, the operation state and the
            // commits only this checkout reaches.
            let _covered = super::retire::SnapshotCoversScope::enter(id, false);
            self.remove_checkout_through_trash(&current, worktree, true)
        };
        // Decided by where the checkout is, not by the move's result: a
        // rename that happened but whose registration cleanup failed has
        // parked it all the same.
        if worktree.exists() {
            if let Err(error) = &moved {
                crate::phase_telemetry::attach(
                    "checkout_park_move_failed",
                    serde_json::json!(bounded_cause(&error.to_string())),
                );
            }
            self.forget_parked(id);
            return Err(ParkRefusal::TrashRefused);
        }
        let what = if plan.dirty {
            format!(
                "its unsaved work is in the snapshot {} (its checkout was at {}; ignored files were discarded)",
                super::snapshot::snapshot_ref(id),
                plan.head
            )
        } else {
            format!("its work is on branch {} at {}", session.branch, plan.head)
        };
        let note = format!(
            "The checkout of session {id} was parked: {what}, and the folder was freed. `{}` \
             (or any push, submit, exec or other command that writes in it) recreates it at {}{}; \
             {}.",
            self.parked_restore_command(id),
            session.worktree_path,
            if plan.dirty {
                " and puts the unsaved work back"
            } else {
                ""
            },
            if plan.dirty {
                "`finish`, `close` and `cleanup` refuse while that work is unsaved (`--abandon --reason` discards it, recorded; the ref then expires 30 days after close)"
            } else {
                "`finish` closes the session without it; ignored files were discarded"
            }
        );
        if let Err(error) = self.store().record_automation_note(
            crate::session_auto_close::NOTE_SENDER,
            id,
            &note,
            Some(PARK_NOTE_FINGERPRINT),
        ) {
            crate::phase_telemetry::add("checkout_park_note_failed", Duration::ZERO);
            crate::warn_unrecorded::<(), _>("leave the parked checkout note", Err(error));
        }
        Ok(())
    }

    /// Whether `worktree` is, right now, the checkout the session was
    /// judged on: a registered worktree (a fresh listing, not the run's
    /// cache) at this path, on the session branch, whose HEAD is the commit
    /// the judgement proved pushed.
    fn checkout_identity_proven(&self, session: &Session, worktree: &Path, head: &str) -> bool {
        let _span = crate::phase_telemetry::span("checkout_park_identity_proof");
        let Ok(inventory) = self.repo_handle().worktree_inventory() else {
            return false;
        };
        let branch = format!("refs/heads/{}", session.branch);
        let Ok(path) = worktree.canonicalize() else {
            return false;
        };
        inventory.iter().any(|entry| {
            !entry.prunable
                && entry
                    .path
                    .canonicalize()
                    .is_ok_and(|entry_path| entry_path == path)
                && entry.branch.as_deref() == Some(branch.as_str())
                && entry.head.as_deref() == Some(head)
        })
    }

    fn forget_parked(&self, session_id: i64) {
        crate::warn_unrecorded(
            "drop a parked record",
            self.update_meta_json(
                CHECKOUT_PARKED_KEY,
                |stored: &mut BTreeMap<i64, ParkedCheckout>| {
                    stored.remove(&session_id);
                },
            ),
        );
    }

    /// Recreate the checkout of the parked open session `session_id` at its
    /// recorded path: from the local branch, else the remote-tracking branch,
    /// else the recorded commit. Verifies the HEAD, flags the preparation
    /// stale and clears the parked record. `Ok(None)` when the session is not
    /// parked. A failure removes what the restore made (the checkout, and a branch it
    /// created), keeps the record and says how to retry.
    pub(crate) fn restore_parked_checkout(
        &self,
        session_id: i64,
    ) -> Result<Option<ParkRestore>, BrokerOpError> {
        let _span = crate::phase_telemetry::span("checkout_park_restore");
        let Some(parked) = self.parked_checkout(session_id) else {
            return Ok(None);
        };
        let session = self.store_ref().session(session_id)?;
        let retry = self.parked_restore_command(session_id);
        let refuse = |reason: String| {
            crate::phase_telemetry::add("checkout_park_restore_failed", Duration::ZERO);
            BrokerOpError::DirtyWorktree {
                id: session_id,
                reason: format!("{reason}; next_action: run `{retry}` again once it is resolved"),
            }
        };
        if session.cleanup_state != crate::SessionCleanupState::Open {
            // Closed since: it closes without a checkout.
            self.forget_parked(session_id);
            return Ok(None);
        }
        let Some(_claim) = self.try_claim_worktree_lifecycle("retire")? else {
            return Err(refuse(
                "another checkout lifecycle operation is running (a retirement run or another restore); retry in a few seconds".into(),
            ));
        };
        let restored = self
            .recreate_parked_checkout(&session, &parked)
            .map_err(refuse)?;
        self.forget_parked(session_id);
        self.mark_session_in_set(
            super::retire::CHECKOUT_RETIREMENT_TRASHED_SESSIONS_KEY,
            session_id,
            false,
        );
        crate::phase_telemetry::add("checkout_park_restored", Duration::ZERO);
        crate::phase_telemetry::add(
            match restored.source {
                "the local branch" => "checkout_park_restored_local",
                "the remote branch" => "checkout_park_restored_remote",
                "the recorded commit" => "checkout_park_restored_commit",
                "its snapshot" => "checkout_park_restored_snapshot",
                _ => "checkout_park_restored_already_present",
            },
            Duration::ZERO,
        );
        Ok(Some(restored))
    }

    /// Accept a checkout already at the recorded path: a registered worktree
    /// of the session branch whose HEAD is the parked commit or descends from
    /// it (a crash between the record and the move, or work done since).
    fn accept_existing_checkout(
        &self,
        parked: &ParkedCheckout,
        path: &Path,
    ) -> Result<ParkRestore, String> {
        let refuse = || {
            crate::phase_telemetry::add(
                "checkout_park_restore_refused_path_exists",
                Duration::ZERO,
            );
            format!(
                "cannot restore the parked checkout: {} exists and is not a checkout of branch {} at or after {}",
                path.display(),
                parked.branch,
                parked.head
            )
        };
        if neutered(ParkCheck::AcceptExisting) {
            return Err(refuse());
        }
        let repo = self.repo_handle();
        let registered = repo
            .worktree_paths()
            .map(|paths| paths.iter().any(|known| same_path(known, path)))
            .unwrap_or(false);
        let checkout = crate::git::GitRepo::discover(path).map_err(|_| refuse())?;
        let on_branch = checkout.current_branch().ok().as_deref() == Some(parked.branch.as_str());
        let head = checkout.head_commit().map_err(|_| refuse())?;
        let descends = head == parked.head
            || matches!(repo.is_ancestor_checked(&parked.head, &head), Ok(true));
        if !registered || !on_branch || !descends {
            return Err(refuse());
        }
        Ok(ParkRestore {
            path: path.to_path_buf(),
            head,
            source: "the checkout already there",
            next_action: None,
            snapshot: None,
        })
    }

    /// Recreate the checkout of a park that held unsaved work: the session
    /// branch (or its saved HEAD, on a `<branch>-restored` branch, when the
    /// branch does not hold it) checked out at `path`, then the snapshot
    /// applied with `git stash apply --index` and verified, exactly as a
    /// retired checkout's reuse does it. A restore that conflicts or does not
    /// verify leaves the checkout as it is, says so in `restore.snapshot`, and
    /// keeps the snapshot ref.
    fn recreate_parked_checkout_from_snapshot(
        &self,
        session: &Session,
        parked: &ParkedCheckout,
        path: &Path,
    ) -> Result<ParkRestore, String> {
        // The record names the snapshot that holds the work: the live ref must
        // still be that one, or nothing is created and the record stays.
        let live = self
            .repo_handle()
            .resolve_ref(&super::snapshot::snapshot_ref(session.id));
        if live.as_deref() != parked.snapshot.as_deref() {
            crate::phase_telemetry::add("checkout_park_restore_snapshot_missing", Duration::ZERO);
            return Err(format!(
                "cannot restore the parked checkout: its snapshot {} is {} (the park recorded {}); nothing was changed",
                super::snapshot::snapshot_ref(session.id),
                live.as_deref()
                    .map_or("gone".to_string(), |oid| format!("now {oid}")),
                parked.snapshot.as_deref().unwrap_or("none"),
            ));
        }
        let stale_registration = self
            .repo_handle()
            .worktree_paths()
            .map(|paths| paths.iter().any(|known| same_path(known, path)))
            .unwrap_or(false);
        if stale_registration {
            crate::phase_telemetry::add("checkout_park_restore_stale_registration", Duration::ZERO);
            self.repo
                .worktree_remove_registered(path, true)
                .map_err(|error| {
                    format!(
                        "cannot restore the parked checkout: the registration left for the missing folder could not be removed ({error})"
                    )
                })?;
        }
        drop(super::retire::take_last_checkout_restore());
        self.recreate_checkout_from_snapshot(session, path)
            .map_err(|reason| format!("cannot restore the parked checkout: {reason}"))?;
        let report = super::retire::peek_last_checkout_restore();
        // A restore that applied nothing (the snapshot could not be read or
        // applied at all) leaves no checkout and keeps the record; one that
        // applied (restored, moved base) or conflicted has put the work back
        // or into the checkout, and the ref is kept.
        if report
            .as_ref()
            .and_then(|report| report.snapshot.as_ref())
            .is_some_and(|snapshot| snapshot.status == "snapshot_restore_failed")
        {
            let removed = self.repo.worktree_remove_registered(path, true);
            // The branch the failed restore created goes with its checkout (a
            // branch left behind would make the next restore believe it
            // existed); one that was there before is never touched.
            let created = report
                .as_ref()
                .and_then(|report| report.snapshot.as_ref())
                .and_then(|snapshot| snapshot.created_branch.clone());
            let mut left_behind = removed.err().map_or(String::new(), |error| {
                format!("; the checkout it made could not be removed ({error})")
            });
            if let Some(branch) = created
                && !neutered(ParkCheck::BranchCleanup)
            {
                match super::retire::run_git_text(self.main_root(), &["branch", "-D", &branch]) {
                    Ok(_) => crate::phase_telemetry::add(
                        "checkout_park_restore_branch_removed",
                        Duration::ZERO,
                    ),
                    Err(error) => {
                        crate::phase_telemetry::add(
                            "checkout_park_restore_cleanup_failed",
                            Duration::ZERO,
                        );
                        left_behind.push_str(&format!(
                            "; the branch it created could not be removed ({error})"
                        ));
                    }
                }
            }
            return Err(format!(
                "cannot restore the parked checkout: snapshot_restore_failed for {}; the parked record and the snapshot are kept{left_behind}",
                super::snapshot::snapshot_ref(session.id),
            ));
        }
        let head = crate::git::GitRepo::discover(path)
            .ok()
            .and_then(|checkout| checkout.head_commit().ok())
            .unwrap_or_default();
        Ok(ParkRestore {
            path: path.to_path_buf(),
            head,
            source: "its snapshot",
            next_action: report
                .as_ref()
                .and_then(|report| report.next_action.clone()),
            snapshot: report,
        })
    }

    fn recreate_parked_checkout(
        &self,
        session: &Session,
        parked: &ParkedCheckout,
    ) -> Result<ParkRestore, String> {
        let path = PathBuf::from(&parked.path);
        let repo = self.repo_handle();
        if std::fs::symlink_metadata(&path).is_ok() {
            return self.accept_existing_checkout(parked, &path);
        }
        // A park that held unsaved work comes back from its snapshot.
        if parked.snapshot.is_some() {
            return self.recreate_parked_checkout_from_snapshot(session, parked, &path);
        }
        let main_root = self.main_root();
        let path_text = path.to_string_lossy().into_owned();
        let local = format!("refs/heads/{}", parked.branch);
        let tracking = format!("refs/remotes/origin/{}", parked.branch);
        // A registration left for the missing folder (the move renamed it but
        // its deregistration failed) would refuse the add. Only that one
        // entry is removed (never `add --force`, which would also override a
        // branch checked out in another worktree).
        let stale_registration = repo
            .worktree_paths()
            .map(|paths| paths.iter().any(|known| same_path(known, &path)))
            .unwrap_or(false);
        if stale_registration {
            crate::phase_telemetry::add("checkout_park_restore_stale_registration", Duration::ZERO);
        }
        let mut add = vec!["worktree".to_string(), "add".to_string()];
        // The branch is created by the restore for the last two sources.
        let (source, created_branch, command): (&'static str, bool, Vec<String>) = if repo
            .resolve_ref(&local)
            .is_some()
        {
            add.extend([path_text, parked.branch.clone()]);
            ("the local branch", false, add)
        } else if repo.resolve_ref(&tracking).is_some() {
            add.extend([
                "-b".into(),
                parked.branch.clone(),
                path_text,
                format!("origin/{}", parked.branch),
            ]);
            ("the remote branch", true, add)
        } else if repo.resolve_ref(&parked.head).is_some() {
            add.extend([
                "-b".into(),
                parked.branch.clone(),
                path_text,
                parked.head.clone(),
            ]);
            ("the recorded commit", true, add)
        } else {
            return Err(format!(
                "cannot restore the parked checkout: branch {} is gone locally and on its remote-tracking ref, and commit {} is not in this repository (fetch it with `git fetch origin {}`)",
                parked.branch, parked.head, parked.branch
            ));
        };
        if stale_registration {
            self.repo
                .worktree_remove_registered(&path, true)
                .map_err(|error| {
                    format!(
                        "cannot restore the parked checkout: the registration left for the missing folder could not be removed ({error})"
                    )
                })?;
        }
        let arguments = command.iter().map(String::as_str).collect::<Vec<_>>();
        super::retire::run_git_text(main_root, &arguments)
            .map_err(|error| format!("cannot restore the parked checkout: {error}"))?;
        let head = crate::git::GitRepo::discover(&path)
            .map_err(|error| error.to_string())
            .and_then(|checkout| checkout.head_commit().map_err(|error| error.to_string()));
        let verified = match &head {
            Ok(head) if *head == parked.head => true,
            // Work added to the branch since is fine: the parked commit is
            // part of it.
            Ok(head) => {
                let moved = matches!(repo.is_ancestor_checked(&parked.head, head), Ok(true));
                if moved {
                    crate::phase_telemetry::add("checkout_park_restore_head_moved", Duration::ZERO);
                }
                moved
            }
            Err(_) => false,
        };
        if !verified {
            // What the restore made goes again: the checkout and, when the
            // restore created it, the branch (a branch left at the wrong
            // commit would make every later restore fail).
            let mut left_behind = String::new();
            if let Err(error) = self.repo.worktree_remove_registered(&path, true) {
                crate::phase_telemetry::add("checkout_park_restore_cleanup_failed", Duration::ZERO);
                left_behind.push_str(&format!(
                    "; the checkout it made could not be removed ({error})"
                ));
            }
            if created_branch && !neutered(ParkCheck::BranchCleanup) {
                match super::retire::run_git_text(main_root, &["branch", "-D", &parked.branch]) {
                    Ok(_) => crate::phase_telemetry::add(
                        "checkout_park_restore_branch_removed",
                        Duration::ZERO,
                    ),
                    Err(error) => {
                        crate::phase_telemetry::add(
                            "checkout_park_restore_cleanup_failed",
                            Duration::ZERO,
                        );
                        left_behind.push_str(&format!(
                            "; the branch it created could not be removed ({error})"
                        ));
                    }
                }
            }
            return Err(format!(
                "cannot restore the parked checkout: it came back at {} instead of {}{left_behind}",
                head.unwrap_or_else(|error| format!("an unreadable HEAD ({error})")),
                parked.head
            ));
        }
        Ok(ParkRestore {
            head: head.unwrap_or_default(),
            next_action: self.flag_restored_dependencies(&path, session.id),
            path,
            source,
            snapshot: None,
        })
    }
}

/// Whether two paths name one folder (equal, or equal parents by their
/// resolved form and equal names: the folder itself may be missing).
fn same_path(known: &Path, path: &Path) -> bool {
    if known == path {
        return true;
    }
    match (
        known.parent(),
        path.parent(),
        known.file_name(),
        path.file_name(),
    ) {
        (Some(known_parent), Some(parent), Some(known_name), Some(name)) => {
            known_name == name
                && matches!(
                    (known_parent.canonicalize(), parent.canonicalize()),
                    (Ok(left), Ok(right)) if left == right
                )
        }
        _ => false,
    }
}

/// Whether the checkout holds Git state of its own that the move into the
/// trash would drop: a per-worktree config, per-worktree refs, or submodule
/// Git directories. An unreadable Git directory counts as state.
fn has_per_worktree_state(worktree: &Path) -> bool {
    let Ok(Some(git_dir)) = crate::git::checked_worktree_git_dir(worktree) else {
        return true;
    };
    let non_empty = |relative: &str| {
        std::fs::read_dir(git_dir.join(relative)).is_ok_and(|mut entries| entries.next().is_some())
    };
    git_dir.join("config.worktree").exists() || non_empty("refs/worktree") || non_empty("modules")
}

thread_local! {
    /// The step that last made a judgement end in `not_examined` on this
    /// thread, with a bounded cause: read by the pass, which counts it by step.
    static NOT_EXAMINED_CAUSE: std::cell::RefCell<Option<(&'static str, String)>> =
        const { std::cell::RefCell::new(None) };
}

/// `NotExamined`, remembering which `step` failed and why. The steps are
/// fixed names (never a path or an id) so the attachment stays bounded.
fn not_examined<E: std::fmt::Display + ?Sized>(step: &'static str, error: &E) -> ParkRefusal {
    NOT_EXAMINED_CAUSE.with(|cause| {
        *cause.borrow_mut() = Some((step, bounded_cause(&error.to_string())));
    });
    ParkRefusal::NotExamined
}

/// A cause bounded for an attachment.
fn bounded_cause(text: &str) -> String {
    text.chars().take(240).collect()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(root: &Path, args: &[&str]) -> String {
        let mut command = Command::new("git");
        let git_keys = std::env::vars_os()
            .map(|(key, _)| key)
            .filter(|key| key.to_string_lossy().starts_with("GIT_"))
            .collect::<Vec<_>>();
        for key in git_keys {
            command.env_remove(key);
        }
        let output = command.args(args).current_dir(root).output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// A repository with a local `origin`, a rule ignoring a file nothing
    /// regenerates, no closed-checkout grace and no process using any
    /// checkout.
    fn fixture() -> (
        tempfile::TempDir,
        crate::test_storage::TestStorage,
        crate::Broker,
    ) {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repository");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["config", "user.name", "Park test"]);
        git(&root, &["config", "user.email", "park@example.invalid"]);
        std::fs::write(
            root.join(".gitignore"),
            "/.aethyme/\nsecrets.local\n.DS_Store\n.aeptus-cache/\n",
        )
        .unwrap();
        std::fs::write(root.join("base.txt"), "base\n").unwrap();
        git(&root, &["add", ".gitignore", "base.txt"]);
        git(&root, &["commit", "-qm", "fixture"]);
        aethyme_testkit::ensure_origin(&root);
        git(&root, &["remote", "set-head", "origin", "main"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nsession_abandoned_after_hours = 72\nclosed_worktree_grace_hours = 0\n",
        )
        .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let broker = storage.open(&root).unwrap();
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
        ));
        (owner, storage, broker)
    }

    /// A session with one pushed commit, left stale: its holder is gone past
    /// the stale grace.
    fn stale_pushed(broker: &mut crate::Broker, label: &str) -> (crate::Session, PathBuf) {
        let (session, worktree) = pushed(broker, label);
        make_stale(broker, &session);
        (session, worktree)
    }

    /// A session with one pushed commit, still live (starting another
    /// session refreshes the others' status, so staleness is set last).
    fn pushed(broker: &mut crate::Broker, label: &str) -> (crate::Session, PathBuf) {
        let session = broker.start_worktree(label, None).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        let file = format!("work-{}.txt", session.id);
        std::fs::write(worktree.join(&file), format!("{label}\n")).unwrap();
        git(&worktree, &["add", &file]);
        git(&worktree, &["commit", "-qm", label]);
        let root = broker.main_root().to_path_buf();
        aethyme_testkit::push_branch(&root, &session.branch);
        (session, worktree)
    }

    fn make_stale(broker: &mut crate::Broker, session: &crate::Session) {
        let holder = crate::session_holder::AgentProcess {
            pid: i64::MAX,
            started: "Mon Jan 1 00:00:00 2024".into(),
            command: "fixture-agent".into(),
        };
        broker
            .store()
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(session.id),
                Some(&crate::events::session_holder_bound_payload(
                    &holder, "fixture", None,
                )),
            )
            .unwrap();
        crate::lease_liveness::record_gone_holders(
            broker.store(),
            &[session.id],
            &crate::session_holder::ProcessTable::parse(""),
        )
        .unwrap();
        let eight_hours = 8 * 3_600_000_i64;
        broker
            .store()
            .connection()
            .execute(
                "UPDATE events SET ts = ts - 3600000 WHERE session_id = ?1 AND kind = ?2",
                rusqlite::params![session.id, crate::events::SESSION_HOLDER_GONE],
            )
            .unwrap();
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET status = 'stale', last_activity_at = ?1 WHERE id = ?2",
                rusqlite::params![crate::clock::epoch_ms() - eight_hours, session.id],
            )
            .unwrap();
    }

    fn judge(broker: &crate::Broker, session_id: i64) -> Result<ParkPlan, ParkRefusal> {
        let session = broker.store_ref().session(session_id).unwrap();
        let far = Instant::now() + Duration::from_secs(600);
        let mut run = broker
            .begin_checkout_retirement_run(far)
            .unwrap()
            .expect("open paths resolve");
        let mut table = None;
        broker.park_verdict(
            &session,
            &mut run,
            &mut table,
            far,
            crate::clock::epoch_ms(),
        )
    }

    /// The verdict and then the snapshot's plan, as the pass makes them.
    fn planned(broker: &crate::Broker, session_id: i64) -> Result<ParkPlan, ParkRefusal> {
        let session = broker.store_ref().session(session_id).unwrap();
        let far = Instant::now() + Duration::from_secs(600);
        let plan = judge(broker, session_id)?;
        broker.park_snapshot_plan(&session, plan, far, &mut false)
    }

    fn pass(broker: &mut crate::Broker) -> ParkReport {
        // The pass runs inside the retirement lane, whose reuse guard
        // judges the folder of every move.
        let _lane = super::super::retire::RetirementLaneScope::enter();
        let far = Instant::now() + Duration::from_secs(600);
        let mut run = broker
            .begin_checkout_retirement_run(far)
            .unwrap()
            .expect("open paths resolve");
        broker.park_stale_checkouts(&mut run, far, PARKS_PER_PASS)
    }

    fn is_open(broker: &crate::Broker, session_id: i64) -> bool {
        broker
            .store_ref()
            .session(session_id)
            .unwrap()
            .cleanup_state
            == crate::SessionCleanupState::Open
    }

    fn branch_tip(broker: &crate::Broker, branch: &str) -> Option<String> {
        broker
            .repo_handle()
            .resolve_ref(&format!("refs/heads/{branch}"))
    }

    /// One stale pushed session per precondition, each breaking only it.
    struct Case {
        refusal: ParkRefusal,
        session: i64,
        /// The checks that, skipped, let this session park.
        neuters: Vec<ParkCheck>,
    }

    fn cases(broker: &mut crate::Broker) -> (i64, Vec<Case>) {
        let (clean, _) = pushed(broker, "clean");
        let mut cases = Vec::new();
        let mut add = |refusal, session: &crate::Session, park| {
            cases.push(Case {
                refusal,
                session: session.id,
                neuters: park,
            });
        };

        let (operation, _) = pushed(broker, "operation");
        broker
            .store()
            .connection()
            .execute(
                "INSERT INTO coordinated_operations (session_id, provider, repository, \
                 scope, effect, status, command_json, pid, created_at, updated_at) \
                 VALUES (?1, 'git', 'fixture', 'scope', 'write', 'running', '[]', 1, 1, 1)",
                [operation.id],
            )
            .unwrap();
        add(
            ParkRefusal::OperationRunning,
            &operation,
            vec![ParkCheck::Operation],
        );

        let (process, tree) = pushed(broker, "process");
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "Finder".into(),
                descriptor: "7".into(),
                file_type: Some("DIR".into()),
                path: std::fs::canonicalize(&tree).unwrap(),
            }]),
        ));
        add(
            ParkRefusal::ProcessUsingCheckout,
            &process,
            vec![ParkCheck::ProcessUse],
        );

        let (state, tree) = pushed(broker, "worktree state");
        let git_dir = PathBuf::from(git(&tree, &["rev-parse", "--absolute-git-dir"]).trim());
        std::fs::write(
            git_dir.join("config.worktree"),
            "[core]\n\tsparseCheckout = false\n",
        )
        .unwrap();
        add(
            ParkRefusal::WorktreeState,
            &state,
            vec![ParkCheck::WorktreeState],
        );

        let (leased, _) = pushed(broker, "explicit lease");
        broker
            .store()
            .connection()
            .execute(
                "INSERT INTO leases (session_id, path, kind, created_at, expires_at, released_at) \
                 VALUES (?1, 'src/', 'explicit', ?2, NULL, NULL)",
                rusqlite::params![leased.id, crate::clock::epoch_ms()],
            )
            .unwrap();
        add(
            ParkRefusal::ExplicitLease,
            &leased,
            vec![ParkCheck::ExplicitLease],
        );
        let (fresh, _) = pushed(broker, "not stale");
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET status = 'active' WHERE id = ?1",
                [fresh.id],
            )
            .unwrap();
        add(ParkRefusal::NotStale, &fresh, vec![ParkCheck::Stale]);
        let mut stale_ids: Vec<crate::Session> = cases
            .iter()
            .filter(|case| case.session != fresh.id)
            .map(|case| broker.store_ref().session(case.session).unwrap())
            .collect();
        stale_ids.push(clean.clone());
        for session in &stale_ids {
            make_stale(broker, session);
        }
        (clean.id, cases)
    }

    /// Every precondition refuses its own session with its own reason, a
    /// clean pushed stale session is judged parkable, and breaking one
    /// precondition (in the code) lets exactly its session through.
    #[test]
    fn each_precondition_refuses_exactly_its_session() {
        let (_owner, _storage, mut broker) = fixture();
        let (clean, cases) = cases(&mut broker);
        assert!(judge(&broker, clean).is_ok(), "{:?}", judge(&broker, clean));
        for case in &cases {
            assert_eq!(
                judge(&broker, case.session).unwrap_err(),
                case.refusal,
                "{}",
                case.refusal.code()
            );
        }
        for broken in &cases {
            neuter_for_test(&broken.neuters);
            for case in &cases {
                let verdict = judge(&broker, case.session);
                if case.neuters == broken.neuters {
                    assert!(
                        verdict.is_ok(),
                        "without the {} check its session parks: {verdict:?}",
                        broken.refusal.code()
                    );
                } else {
                    assert_eq!(
                        verdict.unwrap_err(),
                        case.refusal,
                        "without the {} check, {} still refuses",
                        broken.refusal.code(),
                        case.refusal.code()
                    );
                }
            }
            neuter_for_test(&[]);
        }
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A receipt left `running` by a dead command and quiet past the stale
    /// grace no longer refuses parking; a recent one still does.
    #[test]
    fn a_quiet_receipt_of_a_dead_command_does_not_refuse_parking() {
        let (_owner, _storage, mut broker) = fixture();
        let (quiet, _) = pushed(&mut broker, "quiet receipt");
        let (recent, _) = pushed(&mut broker, "recent receipt");
        make_stale(&mut broker, &quiet);
        make_stale(&mut broker, &recent);
        for (session, age_ms) in [(&quiet, 48 * 3_600_000), (&recent, 23 * 3_600_000)] {
            let receipt = broker
                .store()
                .begin_guarded_exec_receipt(session.id)
                .unwrap();
            broker
                .store()
                .connection()
                .execute(
                    "UPDATE guarded_exec_receipts SET phase = 'running', updated_at_ms = ?1, \
                     created_at_ms = min(created_at_ms, ?1) \
                     WHERE receipt_id = ?2",
                    rusqlite::params![crate::clock::epoch_ms() - age_ms, receipt],
                )
                .unwrap();
        }
        let verdict = judge(&broker, quiet.id);
        assert!(verdict.is_ok(), "{verdict:?}");
        assert_eq!(
            judge(&broker, recent.id),
            Err(ParkRefusal::OperationRunning)
        );
    }

    /// A pid that is proven gone: a child that has exited and been reaped.
    fn dead_pid() -> i64 {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = i64::from(child.id());
        child.wait().unwrap();
        pid
    }

    /// An unresolved operation record of the given kind on the session; the
    /// `live_owner_*` kinds are owned by this test process, the others by a
    /// process proven gone.
    fn leave_unresolved_operation(broker: &mut crate::Broker, session_id: i64, kind: &str) {
        match kind {
            "outcome_unknown_receipt" => {
                let receipt = broker
                    .store()
                    .begin_guarded_exec_receipt(session_id)
                    .unwrap();
                broker
                    .store()
                    .connection()
                    .execute(
                        "UPDATE guarded_exec_receipts SET phase = 'outcome_unknown', \
                         command_outcome = 'unknown' WHERE receipt_id = ?1",
                        [receipt],
                    )
                    .unwrap();
            }
            // Written just now, so the orphan rule (quiet for the stale grace)
            // does not already ignore it: only the idle window overrides it.
            "running_operation" => {
                leave_write(
                    broker,
                    session_id,
                    "running",
                    dead_pid(),
                    crate::clock::epoch_ms(),
                );
            }
            "prepared_operation" => {
                leave_write(
                    broker,
                    session_id,
                    "prepared",
                    dead_pid(),
                    crate::clock::epoch_ms(),
                );
            }
            "live_owner_prepared" => {
                leave_write(
                    broker,
                    session_id,
                    "prepared",
                    i64::from(std::process::id()),
                    crate::clock::epoch_ms(),
                );
            }
            "live_owner_running" => {
                leave_write(
                    broker,
                    session_id,
                    "running",
                    i64::from(std::process::id()),
                    crate::clock::epoch_ms(),
                );
            }
            other => panic!("{other}"),
        }
    }

    fn leave_write(
        broker: &mut crate::Broker,
        session_id: i64,
        status: &str,
        pid: i64,
        at_ms: i64,
    ) {
        broker
            .store()
            .connection()
            .execute(
                "INSERT INTO coordinated_operations (session_id, provider, repository, \
                 scope, effect, status, command_json, pid, created_at, updated_at) \
                 VALUES (?1, 'git', 'fixture', 'scope', 'write', ?2, '[]', ?3, ?4, ?4)",
                rusqlite::params![session_id, status, pid, at_ms],
            )
            .unwrap();
    }

    const UNRESOLVED_KINDS: [&str; 3] = [
        "outcome_unknown_receipt",
        "running_operation",
        "prepared_operation",
    ];
    const LIVE_OWNER_KINDS: [&str; 2] = ["live_owner_prepared", "live_owner_running"];

    /// Idle for the whole window, a session with an unresolved operation
    /// record is parked and the override is counted; the record is untouched.
    #[test]
    fn an_idle_session_with_an_unresolved_operation_is_parked() {
        let (_owner, _storage, mut broker) = fixture();
        for kind in UNRESOLVED_KINDS {
            let (session, tree) = pushed(&mut broker, kind);
            leave_unresolved_operation(&mut broker, session.id, kind);
            make_idle(&mut broker, &session, &tree);
            let recorder = crate::phase_telemetry::Recorder::default();
            let installed = crate::phase_telemetry::install(recorder.clone());
            let report = pass(&mut broker);
            drop(installed);
            assert_eq!(
                report.parked + report.parked_dirty,
                1,
                "{kind}: {report:#?}"
            );
            assert!(!tree.exists(), "{kind}");
            let counters = recorder.totals().1;
            assert_eq!(
                counters.get("checkout_park_operation_unresolved_overridden"),
                Some(&1),
                "{kind}: {counters:?}"
            );
            assert_eq!(
                counters.get("checkout_park_refused_operation_running"),
                None
            );
            let records: i64 = broker
                .store()
                .connection()
                .query_row(
                    "SELECT (SELECT count(*) FROM guarded_exec_receipts WHERE session_id = ?1) \
                     + (SELECT count(*) FROM coordinated_operations WHERE session_id = ?1)",
                    [session.id],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(records, 1, "{kind}: the record is kept");
        }
    }

    /// An idle session whose unresolved coordinated write is owned by a live
    /// process (a command queued behind a lock) is not parked.
    #[test]
    fn an_idle_session_with_a_live_operation_owner_is_not_parked() {
        let (_owner, _storage, mut broker) = fixture();
        let mut trees = Vec::new();
        let mut sessions = Vec::new();
        for kind in LIVE_OWNER_KINDS {
            let (session, tree) = pushed(&mut broker, kind);
            leave_unresolved_operation(&mut broker, session.id, kind);
            sessions.push(session);
            trees.push(tree);
        }
        // Starting a session refreshes the others' status: idle them last.
        for (session, tree) in sessions.iter().zip(&trees) {
            make_idle(&mut broker, session, tree);
        }
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let report = pass(&mut broker);
        drop(installed);
        assert_eq!(report.parked + report.parked_dirty, 0, "{report:#?}");
        assert_eq!(
            report.refused.get("operation_running"),
            Some(&2),
            "{report:#?}"
        );
        assert!(trees.iter().all(|tree| tree.exists()));
        let counters = recorder.totals().1;
        assert_eq!(
            counters.get("checkout_park_operation_owner_alive_kept"),
            Some(&2),
            "{counters:?}"
        );
        assert_eq!(
            counters.get("checkout_park_operation_unresolved_overridden"),
            None
        );
    }

    /// A session whose recorded pid is alive is not parked past an unresolved
    /// receipt, which records no process of its own.
    #[test]
    fn an_idle_session_with_a_live_recorded_pid_is_not_parked_past_a_receipt() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, tree) = pushed(&mut broker, "live session pid");
        leave_unresolved_operation(&mut broker, session.id, "outcome_unknown_receipt");
        make_idle(&mut broker, &session, &tree);
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET pid = ?1 WHERE id = ?2",
                rusqlite::params![i64::from(std::process::id()), session.id],
            )
            .unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let verdict = judge(&broker, session.id);
        drop(installed);
        assert_eq!(verdict, Err(ParkRefusal::OperationRunning));
        assert_eq!(
            recorder
                .totals()
                .1
                .get("checkout_park_operation_owner_alive_kept"),
            Some(&1)
        );
        assert!(tree.exists());
    }

    /// When the operation lookup itself fails, an idle session is parked
    /// (counted) and a session not idle by age is refused `operation_unknown`.
    #[test]
    fn a_failed_operation_lookup_is_overridden_only_when_idle() {
        let (_owner, _storage, mut broker) = fixture();
        let (stale, _stale_tree) = pushed(&mut broker, "lookup fails, stale");
        let (idle, idle_tree) = pushed(&mut broker, "lookup fails, idle");
        make_stale(&mut broker, &stale);
        make_idle(&mut broker, &idle, &idle_tree);
        OPERATION_LOOKUP_FAILS.with(|fails| fails.set(true));
        assert_eq!(judge(&broker, stale.id), Err(ParkRefusal::OperationUnknown));
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let verdict = judge(&broker, idle.id);
        drop(installed);
        OPERATION_LOOKUP_FAILS.with(|fails| fails.set(false));
        assert!(verdict.is_ok(), "{verdict:?}");
        assert_eq!(
            recorder
                .totals()
                .1
                .get("checkout_park_operation_unknown_overridden"),
            Some(&1)
        );
    }

    /// Before the idle window the same records still refuse.
    #[test]
    fn a_session_not_idle_by_age_with_an_unresolved_operation_still_refuses() {
        let (_owner, _storage, mut broker) = fixture();
        for kind in UNRESOLVED_KINDS {
            let (session, _tree) = pushed(&mut broker, kind);
            leave_unresolved_operation(&mut broker, session.id, kind);
            make_stale(&mut broker, &session);
            assert_eq!(
                judge(&broker, session.id),
                Err(ParkRefusal::OperationRunning),
                "{kind}"
            );
        }
    }

    /// The override covers only the operation record: a process using the
    /// checkout still stops an idle session's park.
    #[test]
    fn an_idle_session_with_an_unresolved_operation_and_a_process_in_it_is_refused() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, tree) = pushed(&mut broker, "operation and process");
        leave_unresolved_operation(&mut broker, session.id, "running_operation");
        make_idle(&mut broker, &session, &tree);
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "editor".into(),
                descriptor: "cwd".into(),
                file_type: Some("DIR".into()),
                path: std::fs::canonicalize(&tree).unwrap(),
            }]),
        ));
        let report = pass(&mut broker);
        assert_eq!(report.parked + report.parked_dirty, 0, "{report:#?}");
        assert_eq!(report.refused.get("process_using_checkout"), Some(&1));
        assert_eq!(report.refused.get("operation_running"), None);
        assert!(tree.exists());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A live guarded command holds the checkout's artifact-use lock: its
    /// receipt, aged past the threshold and so ignored as an operation, does
    /// not let the checkout park (`checkout_busy`).
    #[test]
    fn a_live_guarded_command_with_an_aged_receipt_still_refuses_parking_as_busy() {
        let (_owner, _storage, mut broker) = fixture();
        let (live, worktree) = pushed(&mut broker, "aged receipt, live command");
        make_stale(&mut broker, &live);
        let receipt = broker.store().begin_guarded_exec_receipt(live.id).unwrap();
        broker
            .store()
            .connection()
            .execute(
                "UPDATE guarded_exec_receipts SET phase = 'running', updated_at_ms = ?1, \
                 created_at_ms = ?1 WHERE receipt_id = ?2",
                rusqlite::params![crate::clock::epoch_ms() - 72 * 3_600_000, receipt],
            )
            .unwrap();
        assert!(judge(&broker, live.id).is_ok());
        let crate::file_lock::artifact_use::ArtifactUseScopeAdmission::Admitted(_running) =
            crate::file_lock::artifact_use::begin_artifact_use_scope(broker.main_root(), &worktree)
                .unwrap()
        else {
            panic!("artifact-use scope admitted");
        };
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let report = pass(&mut broker);
        drop(installed);
        assert_eq!(report.parked, 0, "{report:#?}");
        assert_eq!(
            recorder
                .totals()
                .1
                .get("checkout_park_refused_checkout_busy"),
            Some(&1)
        );
        assert!(broker.parked_checkout(live.id).is_none());
    }

    fn idle_pushed(broker: &mut crate::Broker, label: &str) -> (crate::Session, PathBuf) {
        let (session, tree) = pushed(broker, label);
        make_idle(broker, &session, &tree);
        (session, tree)
    }

    fn counters_of(recorder: &crate::phase_telemetry::Recorder) -> BTreeMap<String, u64> {
        recorder.totals().1
    }

    /// A leaked `pre_dispatch` marker (no process) quiet for the park idle
    /// window does not keep the checkout from parking; it is counted and the
    /// marker is left in place.
    #[test]
    fn an_old_pre_dispatch_marker_no_longer_blocks_a_park() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, tree) = idle_pushed(&mut broker, "leaked pre-dispatch");
        let marker = crate::file_lock::artifact_use::write_pre_dispatch_marker_for_test(
            broker.main_root(),
            &tree,
            "leaked",
            Duration::from_millis(u64::try_from(PARK_IDLE_AFTER_MS).unwrap())
                + Duration::from_secs(3600),
        )
        .unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let report = pass(&mut broker);
        drop(installed);
        assert_eq!(report.parked, 1, "{report:#?}");
        assert!(broker.parked_checkout(session.id).is_some());
        assert!(marker.is_file(), "the marker is never removed");
        assert!(
            counters_of(&recorder).get("checkout_park_artifact_use_pre_dispatch_passed")
                == Some(&1),
            "one leaked marker counts once per park"
        );
    }

    /// A young `pre_dispatch` marker (its writer may be about to dispatch)
    /// still blocks, as an unknown producer, which is lasting.
    #[test]
    fn a_young_pre_dispatch_marker_still_blocks_a_park() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, tree) = idle_pushed(&mut broker, "young pre-dispatch");
        crate::file_lock::artifact_use::write_pre_dispatch_marker_for_test(
            broker.main_root(),
            &tree,
            "young",
            Duration::from_secs(3600),
        )
        .unwrap();
        let report = pass(&mut broker);
        assert_eq!(report.parked, 0, "{report:#?}");
        assert_eq!(report.refused.get("checkout_unknown_producer"), Some(&1));
        assert!(broker.parked_checkout(session.id).is_none());
        assert!(tree.exists());
    }

    /// A live producer holds the shared lock: the park is refused `checkout_busy`,
    /// which is transient (judged again at once, and parks when it is gone).
    #[test]
    fn a_held_artifact_use_lock_refuses_busy_and_stays_transient() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, tree) = idle_pushed(&mut broker, "live producer");
        // Even a leaked old marker does not matter while the lock is held.
        crate::file_lock::artifact_use::write_pre_dispatch_marker_for_test(
            broker.main_root(),
            &tree,
            "leaked",
            Duration::from_secs(10 * 86_400),
        )
        .unwrap();
        let crate::file_lock::artifact_use::ArtifactUseScopeAdmission::Admitted(running) =
            crate::file_lock::artifact_use::begin_artifact_use_scope(broker.main_root(), &tree)
                .unwrap()
        else {
            panic!("artifact-use scope admitted");
        };
        let report = pass(&mut broker);
        assert_eq!(report.parked, 0, "{report:#?}");
        assert_eq!(report.refused.get("checkout_busy"), Some(&1));
        assert!(!ParkRefusal::CheckoutBusy.lasting());
        drop(running);
        let again = pass(&mut broker);
        assert_eq!(again.skipped_backoff, 0, "{again:#?}");
        assert_eq!(again.parked, 1, "{again:#?}");
        assert!(broker.parked_checkout(session.id).is_some());
    }

    /// A marker inventory that cannot be read (here an empty marker file) still
    /// refuses as transient `checkout_busy`, and is counted apart.
    #[test]
    fn an_unreadable_marker_inventory_refuses_busy_and_is_counted_apart() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, tree) = idle_pushed(&mut broker, "unreadable inventory");
        let marker = crate::file_lock::artifact_use::write_pre_dispatch_marker_for_test(
            broker.main_root(),
            &tree,
            "broken",
            Duration::from_secs(60),
        )
        .unwrap();
        std::fs::write(&marker, b"").unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let report = pass(&mut broker);
        drop(installed);
        assert_eq!(report.refused.get("checkout_busy"), Some(&1), "{report:#?}");
        assert_eq!(
            counters_of(&recorder).get("checkout_park_checkout_busy_error"),
            Some(&1)
        );
        assert!(broker.parked_checkout(session.id).is_none());
    }

    /// A checkout refused for its producers is refused before the snapshot is
    /// taken, so no snapshot time is spent on it.
    #[test]
    fn a_busy_checkout_is_refused_without_spending_a_snapshot() {
        let (_owner, _storage, mut broker) = fixture();
        let (_session, tree) = idle_pushed(&mut broker, "refused before snapshot");
        crate::file_lock::artifact_use::write_pre_dispatch_marker_for_test(
            broker.main_root(),
            &tree,
            "young",
            Duration::from_secs(60),
        )
        .unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let report = pass(&mut broker);
        drop(installed);
        assert_eq!(report.refused.get("checkout_unknown_producer"), Some(&1));
        let counters = counters_of(&recorder);
        assert_eq!(counters.get("checkout_park_snapshot"), None, "{counters:?}");
        assert_eq!(
            counters.get("checkout_park_artifact_use_precheck"),
            Some(&1),
            "{counters:?}"
        );
    }

    /// An unknown-producer refusal is backed off on the next pass, and it
    /// does not end the pass: the sessions behind it are still examined.
    #[test]
    fn an_unknown_producer_refusal_is_backed_off_and_does_not_stall_the_pass() {
        let (_owner, _storage, mut broker) = fixture();
        let (blocked, blocked_tree) = idle_pushed(&mut broker, "oldest, leaked marker");
        set_idle_since(&mut broker, &blocked, 9);
        crate::file_lock::artifact_use::write_pre_dispatch_marker_for_test(
            broker.main_root(),
            &blocked_tree,
            "young",
            Duration::from_secs(60),
        )
        .unwrap();
        let (clean, _) = idle_pushed(&mut broker, "newer, clean");
        let first = pass(&mut broker);
        assert_eq!(first.refused.get("checkout_unknown_producer"), Some(&1));
        assert_eq!(first.parked, 1, "{first:#?}");
        assert!(broker.parked_checkout(clean.id).is_some());
        assert!(!first.more_remaining, "{first:#?}");
        let second = pass(&mut broker);
        assert_eq!(second.skipped_backoff, 1, "{second:#?}");
        assert_eq!(second.examined, 0, "{second:#?}");
    }

    /// Each refusal is counted under its own name, and the pass parks
    /// only the clean session.
    #[test]
    fn the_pass_counts_each_refusal_and_parks_only_the_clean_session() {
        let (_owner, _storage, mut broker) = fixture();
        let (clean, cases) = cases(&mut broker);
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let report = pass(&mut broker);
        drop(installed);
        assert_eq!(report.parked, 1, "{report:#?}");
        assert!(broker.parked_checkout(clean).is_some());
        let counters = recorder.totals().1;
        assert_eq!(counters.get("checkout_park_parked"), Some(&1));
        // A session not recorded stale is never a candidate of the pass.
        for case in cases
            .iter()
            .filter(|case| case.refusal != ParkRefusal::NotStale)
        {
            assert_eq!(
                counters.get(case.refusal.counter()),
                Some(&1),
                "{}: {counters:?}",
                case.refusal.code()
            );
            assert!(broker.parked_checkout(case.session).is_none());
        }
        // Lasting refusals are not examined again until activity moves.
        let again = pass(&mut broker);
        assert_eq!(again.parked, 0);
        assert!(again.skipped_backoff >= 1, "{again:#?}");
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// Park, then restore: the checkout comes back at its path with the same
    /// HEAD, the branch ref was kept, the session stayed open, and the record
    /// is cleared.
    #[test]
    fn a_parked_checkout_is_restored_with_its_head() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "round trip");
        let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_string();
        let report = pass(&mut broker);
        assert_eq!(report.parked, 1, "{report:#?}");
        assert!(!worktree.exists());
        assert!(is_open(&broker, session.id));
        assert_eq!(
            branch_tip(&broker, &session.branch).as_deref(),
            Some(head.as_str())
        );
        let parked = broker.parked_checkout(session.id).unwrap();
        assert_eq!(
            (
                parked.branch.as_str(),
                parked.head.as_str(),
                parked.path.as_str()
            ),
            (
                session.branch.as_str(),
                head.as_str(),
                session.worktree_path.as_str()
            )
        );
        // No registration is left for the folder.
        assert!(
            !git(broker.main_root(), &["worktree", "list", "--porcelain"])
                .contains(&session.worktree_path)
        );

        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let restored = broker.restore_parked_checkout(session.id).unwrap().unwrap();
        drop(installed);
        assert_eq!(restored.head, head);
        assert_eq!(restored.source, "the local branch");
        assert_eq!(git(&worktree, &["rev-parse", "HEAD"]).trim(), head);
        assert!(worktree.join(format!("work-{}.txt", session.id)).exists());
        assert!(broker.parked_checkout(session.id).is_none());
        assert!(is_open(&broker, session.id));
        let counters = recorder.totals().1;
        assert_eq!(counters.get("checkout_park_restored"), Some(&1));
        assert_eq!(counters.get("checkout_park_restore_failed"), None);
        // Not parked any more: nothing to do.
        assert!(
            broker
                .restore_parked_checkout(session.id)
                .unwrap()
                .is_none()
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// With the local branch gone, the checkout comes back from the
    /// remote-tracking branch at the recorded commit.
    #[test]
    fn a_checkout_is_restored_from_the_remote_when_the_local_branch_is_gone() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "branch deleted");
        let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_string();
        assert_eq!(pass(&mut broker).parked, 1);
        git(broker.main_root(), &["branch", "-D", &session.branch]);
        assert!(branch_tip(&broker, &session.branch).is_none());

        let restored = broker.restore_parked_checkout(session.id).unwrap().unwrap();
        assert_eq!(restored.source, "the remote branch");
        assert_eq!(git(&worktree, &["rev-parse", "HEAD"]).trim(), head);
        assert_eq!(
            branch_tip(&broker, &session.branch).as_deref(),
            Some(head.as_str())
        );
        assert!(broker.parked_checkout(session.id).is_none());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A restore that cannot verify the commit removes what it made, keeps
    /// the record and says how to retry.
    #[test]
    fn a_restore_that_cannot_verify_the_head_changes_nothing() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "moved branch");
        assert_eq!(pass(&mut broker).parked, 1);
        // The branch was rewritten to an unrelated commit meanwhile.
        git(
            broker.main_root(),
            &["branch", "-f", &session.branch, "origin/main"],
        );
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let error = broker
            .restore_parked_checkout(session.id)
            .unwrap_err()
            .to_string();
        drop(installed);
        assert!(error.contains("next_action"), "{error}");
        assert!(error.contains(&broker.parked_restore_command(session.id)));
        assert!(!worktree.exists());
        assert!(broker.parked_checkout(session.id).is_some());
        assert_eq!(
            recorder.totals().1.get("checkout_park_restore_failed"),
            Some(&1)
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// While another holder has the lifecycle claim nothing is recreated.
    #[test]
    fn a_restore_takes_the_lifecycle_claim() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "claimed");
        assert_eq!(pass(&mut broker).parked, 1);
        let held = broker
            .try_claim_worktree_lifecycle("retire")
            .unwrap()
            .unwrap();
        let error = broker
            .restore_parked_checkout(session.id)
            .unwrap_err()
            .to_string();
        assert!(error.contains("lifecycle"), "{error}");
        assert!(!worktree.exists());
        drop(held);
        assert!(
            broker
                .restore_parked_checkout(session.id)
                .unwrap()
                .is_some()
        );
        assert!(worktree.exists());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// `start --reuse` goes through the retirement restore, which recreates a
    /// parked session's checkout from its branch.
    #[test]
    fn reuse_recreates_a_parked_checkout() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "reused");
        assert_eq!(pass(&mut broker).parked, 1);
        assert!(broker.recreate_retired_checkout(&worktree).unwrap());
        assert!(worktree.join(format!("work-{}.txt", session.id)).exists());
        assert!(broker.parked_checkout(session.id).is_none());
        // Idempotent.
        assert!(!broker.recreate_retired_checkout(&worktree).unwrap());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A parked session later judged landed or abandoned closes without a
    /// checkout: the lap records it cleaned and its parked record goes.
    #[test]
    fn a_parked_session_closes_normally_without_a_checkout() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "closes");
        let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_string();
        assert_eq!(pass(&mut broker).parked, 1);
        // Landed: its commit is on the default branch now.
        let root = broker.main_root().to_path_buf();
        git(&root, &["merge", "-q", "--ff-only", &head]);
        git(&root, &["push", "-q", "origin", "main"]);
        broker
            .close_abandoning_unpushed(session.id, "landed while parked")
            .unwrap();
        assert!(!worktree.exists());
        let far = Instant::now() + Duration::from_secs(600);
        let report = broker.run_checkout_retirement(far).unwrap();
        assert!(
            broker
                .store_ref()
                .session(session.id)
                .unwrap()
                .cleanup_state
                == crate::SessionCleanupState::Cleaned,
            "{report:#?}"
        );
        assert!(broker.parked_checkout(session.id).is_none());
        assert_eq!(
            branch_tip(&broker, &session.branch).as_deref(),
            Some(head.as_str())
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// Ignored files are disposable, whatever they are: Finder metadata, a
    /// directory the repository ignores, a file nothing regenerates. The
    /// snapshot never reads them, so none keeps a clean checkout from parking.
    #[test]
    fn ignored_files_do_not_block_parking() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "ignored but disposable");
        std::fs::write(worktree.join(".DS_Store"), "finder\n").unwrap();
        std::fs::create_dir_all(worktree.join(".aeptus-cache")).unwrap();
        std::fs::write(worktree.join(".aeptus-cache/entry"), "cache\n").unwrap();
        std::fs::write(worktree.join("secrets.local"), "token\n").unwrap();
        assert!(planned(&broker, session.id).is_ok());
        assert_eq!(pass(&mut broker).parked, 1);
        assert!(!worktree.exists());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// Parks per pass are capped, and a pass with nothing stale is cheap.
    #[test]
    fn a_pass_parks_at_most_its_cap_and_does_nothing_without_candidates() {
        let (_owner, _storage, mut broker) = fixture();
        let empty = pass(&mut broker);
        assert_eq!(empty, ParkReport::default());
        let made: Vec<_> = (0..3)
            .map(|index| pushed(&mut broker, &format!("capped {index}")).0)
            .collect();
        for session in &made {
            make_stale(&mut broker, session);
        }
        let far = Instant::now() + Duration::from_secs(600);
        let mut run = broker.begin_checkout_retirement_run(far).unwrap().unwrap();
        let report = broker.park_stale_checkouts(&mut run, far, 2);
        assert_eq!(report.parked, 2, "{report:#?}");
        assert!(report.more_remaining);
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// The snapshot has a budget of its own, whatever the pass's deadline
    /// leaves: with a deadline whose half is a few milliseconds, the park
    /// still grants the whole snapshot budget, the snapshot completes, and
    /// the checkout parks. Reverting to the pass's share grants milliseconds.
    #[test]
    fn the_park_snapshot_gets_a_fresh_budget_not_the_pass_share() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "fresh snapshot budget");
        let plan = judge(&broker, session.id).unwrap();
        SNAPSHOT_BUDGET_GRANTED.with(|granted| granted.borrow_mut().clear());
        let tight = Instant::now() + Duration::from_millis(20);
        let mut overran = false;
        let planned = broker
            .park_snapshot_plan(&session, plan, tight, &mut overran)
            .expect("the snapshot completes under its own budget");
        let granted = SNAPSHOT_BUDGET_GRANTED.with(|granted| granted.borrow().clone());
        assert_eq!(granted, vec![PARK_SNAPSHOT_BUDGET]);
        assert!(
            overran,
            "a snapshot slower than a 10 ms share spent the fresh budget"
        );
        assert!(planned.snapshot.is_some());
        // The snapshot is kept: the whole park through the pass reuses it.
        assert_eq!(pass(&mut broker).parked, 1);
        assert!(!worktree.exists());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// After a snapshot that spent the fresh budget the pass stops with work
    /// remaining and counts it; the next pass continues.
    #[test]
    fn a_pass_stops_after_one_fresh_budget_snapshot() {
        let (_owner, _storage, mut broker) = fixture();
        let made: Vec<_> = (0..2)
            .map(|index| pushed(&mut broker, &format!("one fresh {index}")).0)
            .collect();
        for session in &made {
            make_stale(&mut broker, session);
        }
        SNAPSHOT_OVERRAN.with(|overran| overran.set(true));
        let first = pass(&mut broker);
        SNAPSHOT_OVERRAN.with(|overran| overran.set(false));
        assert_eq!(first.parked, 1, "{first:#?}");
        assert_eq!(first.examined, 1, "{first:#?}");
        assert!(first.more_remaining);
        let second = pass(&mut broker);
        assert_eq!(second.parked, 1, "{second:#?}");
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A snapshot that runs out of its whole budget backs its session off
    /// without ending the pass: the next candidate is examined in the same
    /// pass, and the next pass skips the slow one.
    #[test]
    fn a_snapshot_deadline_backs_the_session_off_and_the_pass_goes_on() {
        let (_owner, _storage, mut broker) = fixture();
        let made: Vec<_> = (0..2)
            .map(|index| pushed(&mut broker, &format!("slow snapshot {index}")).0)
            .collect();
        for session in &made {
            make_stale(&mut broker, session);
        }
        SNAPSHOT_FAILS_DEADLINE.with(|fails| fails.set(true));
        let first = pass(&mut broker);
        assert_eq!(first.examined, 2, "{first:#?}");
        assert_eq!(first.parked, 1, "{first:#?}");
        assert_eq!(
            first.refused.get("snapshot_deadline"),
            Some(&1),
            "{first:#?}"
        );
        let second = pass(&mut broker);
        assert_eq!(second.skipped_backoff, 1, "{second:#?}");
        assert_eq!(second.examined, 0, "{second:#?}");
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A checkout the move renamed but did not deregister is registered at a
    /// missing path: the restore overrides that registration.
    #[test]
    fn a_stale_registration_does_not_block_the_restore() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "stale registration");
        assert_eq!(pass(&mut broker).parked, 1);
        // Put the registration back, then take the folder away from under it.
        git(
            broker.main_root(),
            &[
                "worktree",
                "add",
                "-q",
                worktree.to_str().unwrap(),
                &session.branch,
            ],
        );
        std::fs::rename(&worktree, worktree.with_extension("moved")).unwrap();
        assert!(
            git(broker.main_root(), &["worktree", "list", "--porcelain"])
                .contains(&session.worktree_path)
        );
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let restored = broker.restore_parked_checkout(session.id).unwrap().unwrap();
        drop(installed);
        assert_eq!(restored.source, "the local branch");
        assert!(worktree.join("base.txt").exists());
        assert_eq!(
            recorder
                .totals()
                .1
                .get("checkout_park_restore_stale_registration"),
            Some(&1)
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A restore that creates the branch and then cannot verify the commit
    /// deletes that branch, so the next restore, once the source is right,
    /// succeeds instead of failing for good.
    #[test]
    fn a_branch_the_restore_created_at_the_wrong_commit_does_not_stay() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "wrong commit");
        let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_string();
        assert_eq!(pass(&mut broker).parked, 1);
        git(broker.main_root(), &["branch", "-D", &session.branch]);
        let tracking = format!("refs/remotes/origin/{}", session.branch);
        git(
            broker.main_root(),
            &["update-ref", &tracking, "origin/main"],
        );
        let neuters = [(true, "kept"), (false, "removed")];
        for (neutered_cleanup, outcome) in neuters {
            neuter_for_test(if neutered_cleanup {
                &[ParkCheck::BranchCleanup]
            } else {
                &[]
            });
            assert!(broker.restore_parked_checkout(session.id).is_err());
            assert!(!worktree.exists());
            let left = branch_tip(&broker, &session.branch).is_some();
            assert_eq!(
                left, neutered_cleanup,
                "branch {outcome} after a failed restore"
            );
            if neutered_cleanup {
                git(broker.main_root(), &["branch", "-D", &session.branch]);
            }
        }
        neuter_for_test(&[]);
        // The source is right again.
        git(broker.main_root(), &["update-ref", &tracking, &head]);
        let restored = broker.restore_parked_checkout(session.id).unwrap().unwrap();
        assert_eq!(restored.source, "the remote branch");
        assert_eq!(git(&worktree, &["rev-parse", "HEAD"]).trim(), head);
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A checkout of the session branch already at the recorded path, at the
    /// parked commit or beyond it (a crash after the record was written, or
    /// commits made since), is accepted and the record cleared; anything
    /// else there is refused and counted.
    #[test]
    fn an_existing_checkout_of_the_branch_is_accepted() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "already there");
        assert_eq!(pass(&mut broker).parked, 1);
        git(
            broker.main_root(),
            &[
                "worktree",
                "add",
                "-q",
                worktree.to_str().unwrap(),
                &session.branch,
            ],
        );
        std::fs::write(worktree.join("later.txt"), "later\n").unwrap();
        git(&worktree, &["add", "later.txt"]);
        git(&worktree, &["commit", "-qm", "work since"]);
        let later = git(&worktree, &["rev-parse", "HEAD"]).trim().to_string();

        neuter_for_test(&[ParkCheck::AcceptExisting]);
        assert!(broker.restore_parked_checkout(session.id).is_err());
        assert!(broker.parked_checkout(session.id).is_some());
        neuter_for_test(&[]);

        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let restored = broker.restore_parked_checkout(session.id).unwrap().unwrap();
        drop(installed);
        assert_eq!(restored.source, "the checkout already there");
        assert_eq!(restored.head, later);
        assert!(broker.parked_checkout(session.id).is_none());
        assert_eq!(
            recorder
                .totals()
                .1
                .get("checkout_park_restored_already_present"),
            Some(&1)
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A folder at the path that is no checkout of the branch is refused and
    /// counted, and left alone.
    #[test]
    fn a_foreign_folder_at_the_path_is_refused() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "foreign folder");
        assert_eq!(pass(&mut broker).parked, 1);
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(worktree.join("mine.txt"), "not yours\n").unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        assert!(broker.restore_parked_checkout(session.id).is_err());
        drop(installed);
        assert!(worktree.join("mine.txt").exists());
        assert!(broker.parked_checkout(session.id).is_some());
        assert_eq!(
            recorder
                .totals()
                .1
                .get("checkout_park_restore_refused_path_exists"),
            Some(&1)
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// `status` and `finish` never restore: `status` shows the parked state
    /// and the command that restores, and `finish` closes the session without
    /// a checkout.
    #[test]
    fn status_shows_the_parked_state_and_finish_needs_no_checkout() {
        assert!(!command_restores_parked_checkout("status"));
        assert!(!command_restores_parked_checkout("finish"));
        assert!(!command_restores_parked_checkout("close"));
        assert!(command_restores_parked_checkout("push"));
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "status and finish");
        assert_eq!(pass(&mut broker).parked, 1);
        let advice = broker
            .session_status_advice(session.id, crate::clock::epoch_ms())
            .unwrap();
        let row = advice
            .iter()
            .find(|row| row.id == "checkout_parked")
            .expect("status says the checkout is parked");
        assert_eq!(
            row.commands,
            vec![broker.parked_restore_command(session.id)]
        );
        assert!(!worktree.exists(), "status restored nothing");
        let report = broker.finish(session.id).unwrap();
        assert!(report.closed, "{report:#?}");
        assert!(!worktree.exists(), "finish restored nothing");
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// The checkout's HEAD moving between the judgement and the move keeps
    /// the checkout and records nothing.
    #[test]
    fn a_commit_between_the_verdict_and_the_move_keeps_the_checkout() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "moved head");
        let plan = judge(&broker, session.id).expect("parkable");
        std::fs::write(worktree.join("late.txt"), "late\n").unwrap();
        git(&worktree, &["add", "late.txt"]);
        git(&worktree, &["commit", "-qm", "late"]);
        let far = Instant::now() + Duration::from_secs(600);
        let mut run = broker.begin_checkout_retirement_run(far).unwrap().unwrap();
        let current = broker.store_ref().session(session.id).unwrap();
        assert_eq!(
            broker.park_under_claim(&current, &plan, &mut run, far),
            Err(ParkRefusal::Changed)
        );
        assert!(worktree.exists());
        assert!(broker.parked_checkout(session.id).is_none());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A move into the trash that fails leaves the checkout in place and
    /// rolls the parked record back.
    #[test]
    fn a_failed_move_rolls_the_record_back() {
        use std::os::unix::fs::PermissionsExt;
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "failed move");
        let plan = planned(&broker, session.id).expect("parkable");
        let pool = worktree.parent().unwrap().to_path_buf();
        let original = std::fs::metadata(&pool).unwrap().permissions();
        std::fs::set_permissions(&pool, std::fs::Permissions::from_mode(0o555)).unwrap();
        let far = Instant::now() + Duration::from_secs(600);
        let mut run = broker.begin_checkout_retirement_run(far).unwrap().unwrap();
        let current = broker.store_ref().session(session.id).unwrap();
        let outcome = broker.park_under_claim(&current, &plan, &mut run, far);
        std::fs::set_permissions(&pool, original).unwrap();
        assert_eq!(outcome, Err(ParkRefusal::TrashRefused));
        assert!(worktree.exists());
        assert!(broker.parked_checkout(session.id).is_none());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A branch checked out in another worktree is not overridden: the restore
    /// is refused, nothing is created, and the record stays.
    #[test]
    fn a_branch_checked_out_elsewhere_refuses_the_restore() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "branch elsewhere");
        assert_eq!(pass(&mut broker).parked, 1);
        let elsewhere = worktree.with_extension("elsewhere");
        git(
            broker.main_root(),
            &[
                "worktree",
                "add",
                "-q",
                elsewhere.to_str().unwrap(),
                &session.branch,
            ],
        );
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let error = broker
            .restore_parked_checkout(session.id)
            .unwrap_err()
            .to_string();
        drop(installed);
        assert!(error.contains("already"), "{error}");
        assert!(error.contains(&broker.parked_restore_command(session.id)));
        assert!(!worktree.exists());
        assert!(elsewhere.exists(), "the other checkout is untouched");
        assert!(broker.parked_checkout(session.id).is_some());
        assert_eq!(
            recorder.totals().1.get("checkout_park_restore_failed"),
            Some(&1)
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// The command that restores does not depend on a preparation: the
    /// repository here declares none.
    #[test]
    fn the_restore_command_needs_no_preparation_when_none_is_declared() {
        let (_owner, _storage, broker) = fixture();
        assert_eq!(
            broker.parked_restore_command(7),
            "aethyme broker advanced exec --session 7 -- true"
        );
        std::fs::write(
            broker.main_root().join(".aethyme/prepare.toml"),
            "[[step]]\nname = \"deps\"\ncommand = \"true\"\noutputs = [\"node_modules\"]\n",
        )
        .unwrap();
        if matches!(
            crate::preparation::load_config(broker.main_root()),
            Ok(Some(_))
        ) {
            assert_eq!(
                broker.parked_restore_command(7),
                "aethyme broker submit prepare --session 7"
            );
        }
    }
    /// An open session has no recorded close, so the lane's reuse guard
    /// cannot decide from a creation time: the park proves the identity
    /// itself and parks. Without the proof the move is refused, and a
    /// checkout that is not the registered one on the session branch at the
    /// judged commit is never proven.
    #[test]
    fn an_open_checkout_with_no_recorded_close_parks_on_its_proven_identity() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "identity");
        assert!(session.closed_at.is_none() && session.cleanup_completed_at.is_none());
        let report = pass(&mut broker);
        assert_eq!(report.parked, 1, "{report:#?}");
        assert!(!worktree.exists());

        // The same checkout, with the proof neutered away from the park (the
        // guard never gets it): refused for the unknown creation time.
        let (other, other_tree) = stale_pushed(&mut broker, "unproven");
        {
            let _lane = super::super::retire::RetirementLaneScope::enter();
            let current = broker.store_ref().session(other.id).unwrap();
            assert_eq!(
                broker.reused_path_keep(&current, &other_tree, false),
                Some("creation_time_unknown")
            );
            assert_eq!(
                broker.reused_path_keep_proven(&current, &other_tree, false, true),
                None
            );
        }
        // Without the proof in force the move itself is refused.
        let _lane = super::super::retire::RetirementLaneScope::enter();
        let current = broker.store_ref().session(other.id).unwrap();
        let refused = broker.prepare_checkout_for_trash(&current, &other_tree);
        assert!(refused.is_err(), "{refused:?}");
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A creation time that is known and later than the session's close is
    /// still a recreated folder, proof or not.
    #[test]
    fn a_known_creation_time_after_the_close_is_refused_even_when_proven() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "recreated");
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET created_at = ?1, closed_at = ?2 WHERE id = ?3",
                rusqlite::params![
                    session.created_at - 7_200_000,
                    session.created_at - 3_600_000,
                    session.id
                ],
            )
            .unwrap();
        let current = broker.store_ref().session(session.id).unwrap();
        assert!(current.closed_at.is_some());
        let _lane = super::super::retire::RetirementLaneScope::enter();
        for proven in [false, true] {
            assert_eq!(
                broker.reused_path_keep_proven(&current, &worktree, false, proven),
                Some("created_after_close"),
                "proven: {proven}"
            );
        }
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A parked checkout that is not the registered worktree on its session
    /// branch at the judged commit gets no proof, and with the identity
    /// proof skipped in the code it would park.
    #[test]
    fn identity_is_not_proven_for_a_checkout_on_another_branch() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "branch moved");
        let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_string();
        assert!(broker.checkout_identity_proven(&session, &worktree, &head));
        assert!(!broker.checkout_identity_proven(&session, &worktree, "0000000"));
        git(&worktree, &["checkout", "-q", "--detach"]);
        assert!(!broker.checkout_identity_proven(&session, &worktree, &head));
        let report = pass(&mut broker);
        assert_eq!(report.parked, 0, "{report:#?}");
        assert!(worktree.exists());
        neuter_for_test(&[ParkCheck::IdentityProof]);
        let report = pass(&mut broker);
        neuter_for_test(&[]);
        assert_eq!(
            report.parked, 1,
            "without the proof check it parks: {report:#?}"
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A failing step is attached to the pass as the cause of its
    /// `not_examined` refusals, by step.
    #[test]
    fn the_not_examined_cause_is_attached_by_step() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, _worktree) = stale_pushed(&mut broker, "no lease table");
        broker
            .store()
            .connection()
            .execute("ALTER TABLE leases RENAME TO leases_gone", [])
            .unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let report = pass(&mut broker);
        drop(installed);
        assert_eq!(report.parked, 0, "{report:#?}");
        assert_eq!(report.refused.get("not_examined"), Some(&1), "{report:#?}");
        let attached = recorder.attachments();
        let cause = attached
            .get("checkout_park_not_examined_cause")
            .unwrap_or_else(|| panic!("no cause attached: {attached:?}"));
        assert_eq!(cause["leases"]["count"], 1, "{cause}");
        assert!(cause["leases"]["sample"].as_str().is_some());
        assert!(broker.parked_checkout(session.id).is_none());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A park whose run deadline is spent when the claimed half starts still
    /// moves the checkout: the pins and the move get their own budget. With
    /// that budget skipped (the old behaviour) the pins stop at their limit
    /// and the move is refused, which is what an incomplete pin must do.
    #[test]
    fn a_spent_run_deadline_does_not_refuse_the_pins() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "spent deadline");
        let session = broker.store_ref().session(session.id).unwrap();
        let _lane = super::super::retire::RetirementLaneScope::enter();
        let far = Instant::now() + Duration::from_secs(600);
        let mut run = broker
            .begin_checkout_retirement_run(far)
            .unwrap()
            .expect("open paths resolve");
        let plan = planned(&broker, session.id).expect("parkable");
        let spent = Instant::now();
        let _expired = crate::git::limit_git_until(spent);

        // The old behaviour: the move runs under the spent deadline.
        neuter_for_test(&[ParkCheck::MoveBudget]);
        let refused = broker.park_move(&session, &plan, &mut run, spent);
        neuter_for_test(&[]);
        assert!(refused.is_err(), "{refused:?}");
        assert!(worktree.exists());
        assert!(broker.parked_checkout(session.id).is_none());

        broker
            .park_move(&session, &plan, &mut run, spent)
            .expect("the claimed half has its own budget");
        assert!(!worktree.exists());
        assert!(broker.parked_checkout(session.id).is_some());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A parkable session judged and snapshotted, then written to before the
    /// move: the plan is made from the state before the write.
    fn planned_then_written(
        broker: &mut crate::Broker,
        label: &str,
    ) -> (
        crate::Session,
        PathBuf,
        ParkPlan,
        super::super::retire::RetireRun,
    ) {
        let (session, worktree) = stale_pushed(broker, label);
        let session = broker.store_ref().session(session.id).unwrap();
        let far = Instant::now() + Duration::from_secs(600);
        let run = broker
            .begin_checkout_retirement_run(far)
            .unwrap()
            .expect("open paths resolve");
        let plan = planned(broker, session.id).expect("parkable");
        std::fs::write(worktree.join("late.txt"), "written after the snapshot\n").unwrap();
        (session, worktree, plan, run)
    }

    /// The tree hash under the claim catches a file written between the
    /// snapshot and the move: the checkout stays, nothing is recorded.
    #[test]
    fn the_claim_recheck_catches_a_write_after_the_snapshot() {
        let (_owner, _storage, mut broker) = fixture();
        let _lane = super::super::retire::RetirementLaneScope::enter();
        let (session, worktree, plan, mut run) = planned_then_written(&mut broker, "written");
        let far = Instant::now() + Duration::from_secs(600);
        let refused = broker.park_move(&session, &plan, &mut run, far);
        assert_eq!(refused, Err(ParkRefusal::Changed));
        assert!(worktree.exists());
        assert!(broker.parked_checkout(session.id).is_none());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// Without the re-check the same checkout parks with a snapshot that
    /// does not hold the late file.
    #[test]
    fn without_the_claim_recheck_a_late_write_would_park() {
        let (_owner, _storage, mut broker) = fixture();
        let _lane = super::super::retire::RetirementLaneScope::enter();
        let (session, worktree, plan, mut run) =
            planned_then_written(&mut broker, "written neutered");
        let far = Instant::now() + Duration::from_secs(600);
        neuter_for_test(&[ParkCheck::ClaimTreeRecheck]);
        let outcome = broker.park_move(&session, &plan, &mut run, far);
        neuter_for_test(&[]);
        assert_eq!(outcome, Ok(()));
        assert!(!worktree.exists());
        assert!(broker.parked_checkout(session.id).is_some());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    // ---- Idle parking of checkouts holding unsaved work ----

    /// Every file of the checkout outside `.git`, by relative path.
    fn files_of(worktree: &Path) -> BTreeMap<String, Vec<u8>> {
        fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if entry.file_name() == ".git" || entry.file_name() == ".jj" {
                    continue;
                }
                if entry.file_type().unwrap().is_dir() {
                    walk(base, &path, out);
                } else {
                    out.insert(
                        path.strip_prefix(base).unwrap().display().to_string(),
                        std::fs::read(&path).unwrap(),
                    );
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(worktree, worktree, &mut out);
        out
    }

    fn set_mtime(path: &Path, when: std::time::SystemTime) {
        std::fs::File::open(path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }

    /// Make the checkout look untouched for ten days: the files and the Git
    /// files that show activity, and, unless `keep_reflog`, the reflog's own
    /// entry times.
    fn age_checkout(worktree: &Path, keep_reflog: bool) {
        let old = std::time::SystemTime::now() - Duration::from_secs(10 * 86_400);
        let old_epoch = old.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let admin = PathBuf::from(git(worktree, &["rev-parse", "--absolute-git-dir"]).trim());
        let reflog = admin.join("logs/HEAD");
        if !keep_reflog && let Ok(text) = std::fs::read_to_string(&reflog) {
            let rewritten: String = text
                .lines()
                .map(|line| match line.split_once("> ") {
                    Some((head, tail)) => {
                        let rest = tail.split_once(' ').map_or("", |(_, rest)| rest);
                        format!("{head}> {old_epoch} {rest}\n")
                    }
                    None => format!("{line}\n"),
                })
                .collect();
            std::fs::write(&reflog, rewritten).unwrap();
        }
        fn walk(dir: &Path, old: std::time::SystemTime) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                if entry.file_name() == ".git" {
                    continue;
                }
                if entry.file_type().unwrap().is_dir() {
                    walk(&entry.path(), old);
                }
                set_mtime(&entry.path(), old);
            }
            set_mtime(dir, old);
        }
        walk(worktree, old);
        set_mtime(&admin.join("HEAD"), old);
        set_mtime(&admin.join("index"), old);
        if !keep_reflog && reflog.exists() {
            set_mtime(&reflog, old);
        }
    }

    /// The session recorded idle for four days, its checkout untouched for
    /// ten: dirty it first, a write refreshes the evidence.
    fn make_idle(broker: &mut crate::Broker, session: &crate::Session, worktree: &Path) {
        age_checkout(worktree, false);
        set_idle_since(broker, session, 4);
    }

    fn set_idle_since(broker: &mut crate::Broker, session: &crate::Session, days: i64) {
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET status = 'idle', last_activity_at = ?1 WHERE id = ?2",
                rusqlite::params![crate::clock::epoch_ms() - days * 86_400_000, session.id],
            )
            .unwrap();
    }

    fn disable_dirty_parking(broker: &mut crate::Broker) {
        broker
            .store()
            .meta_set(PARK_DIRTY_ENABLED_KEY, "false")
            .unwrap();
    }

    fn enable_dirty_parking(broker: &mut crate::Broker) {
        broker
            .store()
            .meta_set(PARK_DIRTY_ENABLED_KEY, "true")
            .unwrap();
    }

    fn forget_refusals(broker: &mut crate::Broker) {
        broker
            .store()
            .meta_set(CHECKOUT_PARK_REFUSED_KEY, "{}")
            .unwrap();
    }

    /// A session with a pushed commit and unsaved work of `kind`.
    fn dirty_session(
        broker: &mut crate::Broker,
        label: &str,
        kind: &str,
    ) -> (crate::Session, PathBuf) {
        let (session, tree) = pushed(broker, label);
        match kind {
            "unstaged" => std::fs::write(tree.join("base.txt"), "edited, not staged\n").unwrap(),
            "untracked" => {
                std::fs::create_dir_all(tree.join("notes/deep")).unwrap();
                std::fs::write(tree.join("notes/deep/todo.txt"), "untracked\n").unwrap();
                std::fs::write(tree.join("binary.bin"), [0_u8, 159, 255, 10, 13, 0]).unwrap();
            }
            "staged" => {
                std::fs::write(tree.join("added.txt"), "newly staged\n").unwrap();
                std::fs::write(tree.join("base.txt"), "staged edit\n").unwrap();
                git(&tree, &["add", "added.txt", "base.txt"]);
                std::fs::write(tree.join("base.txt"), "staged edit, then another\n").unwrap();
            }
            "merge" => {
                git(&tree, &["branch", "other", "HEAD~1"]);
                std::fs::write(tree.join("base.txt"), "side A\n").unwrap();
                git(&tree, &["commit", "-qam", "side A"]);
                git(&tree, &["checkout", "-q", "other"]);
                std::fs::write(tree.join("base.txt"), "side B\n").unwrap();
                git(&tree, &["commit", "-qam", "side B"]);
                git(&tree, &["checkout", "-q", &session.branch]);
                let merge = Command::new("git")
                    .args(["merge", "other"])
                    .current_dir(&tree)
                    .output()
                    .unwrap();
                assert!(!merge.status.success(), "the merge conflicts");
                assert!(git(&tree, &["status", "--porcelain"]).contains("UU base.txt"));
            }
            other => panic!("unknown kind {other}"),
        }
        (session, tree)
    }

    /// Dirty, untracked, staged and in-progress-merge checkouts of an idle
    /// session park once enforcement is on, and come back byte for byte.
    #[test]
    fn unsaved_work_parks_and_restores_byte_exact() {
        for kind in ["unstaged", "untracked", "staged", "merge"] {
            let (_owner, _storage, mut broker) = fixture();
            let (session, tree) = dirty_session(&mut broker, kind, kind);
            let before = files_of(&tree);
            let status_before = git(&tree, &["status", "--porcelain"]);
            let staged_before = git(&tree, &["diff", "--cached"]);
            make_idle(&mut broker, &session, &tree);
            enable_dirty_parking(&mut broker);

            let recorder = crate::phase_telemetry::Recorder::default();
            let installed = crate::phase_telemetry::install(recorder.clone());
            let report = pass(&mut broker);
            drop(installed);
            assert_eq!(report.parked, 1, "{kind}: {report:#?}");
            assert_eq!(report.parked_dirty, 1, "{kind}: {report:#?}");
            assert!(!tree.exists(), "{kind}");
            let counters = recorder.totals().1;
            assert_eq!(counters.get("checkout_park_parked_dirty"), Some(&1));
            let parked = broker.parked_checkout(session.id).unwrap();
            let current = broker.store_ref().session(session.id).unwrap();
            assert_eq!(
                branch_tip(&broker, "refs/aethyme/snapshots/none").as_deref(),
                None
            );
            assert_eq!(
                broker
                    .repo_handle()
                    .resolve_ref(&super::super::snapshot::snapshot_ref(session.id))
                    .as_deref(),
                parked.snapshot.as_deref(),
                "{kind}: the record names the snapshot's envelope"
            );
            assert!(broker.parked_holds_unsaved_work(&current), "{kind}");
            assert!(broker.parked_head(&current).is_none(), "{kind}");
            assert!(is_open(&broker, session.id));

            drop(super::super::retire::take_last_checkout_restore());
            let recorder = crate::phase_telemetry::Recorder::default();
            let installed = crate::phase_telemetry::install(recorder.clone());
            let restored = broker.restore_parked_checkout(session.id).unwrap().unwrap();
            drop(installed);
            assert_eq!(restored.source, "its snapshot", "{kind}");
            let report = restored.snapshot.as_ref().expect("restore.snapshot");
            let snapshot = report.snapshot.as_ref().unwrap();
            assert_eq!(snapshot.status, "restored", "{kind}: {snapshot:?}");
            assert!(!snapshot.base_moved && !snapshot.off_branch, "{kind}");
            assert_eq!(files_of(&tree), before, "{kind}: captured files are exact");
            if kind != "merge" {
                assert_eq!(git(&tree, &["status", "--porcelain"]), status_before);
                assert_eq!(git(&tree, &["diff", "--cached"]), staged_before);
            }
            assert!(
                restored
                    .lines(session.id)
                    .iter()
                    .any(|line| line.starts_with("Restored the parked checkout")),
                "{kind}"
            );
            assert!(broker.parked_checkout(session.id).is_none());
            let counters = recorder.totals().1;
            assert_eq!(counters.get("checkout_snapshot_restore_ok"), Some(&1));
            assert_eq!(counters.get("checkout_park_restored_snapshot"), Some(&1));
            // The snapshot stays: it is the live copy until the session closes.
            assert!(
                broker
                    .repo_handle()
                    .resolve_ref(&super::super::snapshot::snapshot_ref(session.id))
                    .is_some()
            );
            crate::session_holder::set_process_use_snapshot_for_tests(None);
        }
    }

    /// `start --reuse` restores the parked checkout from its snapshot and
    /// reports `restore.snapshot` as it does for a retired one.
    #[test]
    fn reuse_restores_a_dirty_park_and_reports_the_snapshot() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, tree) = dirty_session(&mut broker, "reuse", "unstaged");
        make_idle(&mut broker, &session, &tree);
        enable_dirty_parking(&mut broker);
        assert_eq!(pass(&mut broker).parked_dirty, 1);
        drop(super::super::retire::take_last_checkout_restore());
        assert!(broker.recreate_retired_checkout(&tree).unwrap());
        let restored = super::super::retire::take_last_checkout_restore()
            .expect("a restore report")
            .snapshot
            .expect("restore.snapshot");
        assert_eq!(restored.status, "restored");
        assert_eq!(
            std::fs::read_to_string(tree.join("base.txt")).unwrap(),
            "edited, not staged\n"
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// Dirty parking is on by default: an idle quiet dirty checkout parks
    /// with its snapshot held and restores with its files.
    #[test]
    fn dirty_parking_is_on_by_default() {
        let (_owner, _storage, mut broker) = fixture();
        let (dirty, dirty_tree) = dirty_session(&mut broker, "default on", "untracked");
        make_idle(&mut broker, &dirty, &dirty_tree);
        assert!(broker.park_dirty_enabled());
        let report = pass(&mut broker);
        assert_eq!(report.parked_dirty, 1, "{report:#?}");
        assert_eq!(report.would_park_dirty, 0, "{report:#?}");
        assert!(!dirty_tree.exists());
        let record = broker.parked_checkout(dirty.id).expect("parked");
        assert!(record.snapshot.is_some(), "the snapshot is held");
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// With the switch set to false a dirty checkout stays, is counted, and a
    /// clean one parks all the same; turning enforcement on parks it.
    #[test]
    fn report_only_keeps_the_dirty_checkout_and_counts_it() {
        let (_owner, _storage, mut broker) = fixture();
        let (dirty, dirty_tree) = dirty_session(&mut broker, "report only", "untracked");
        let (clean, clean_tree) = pushed(&mut broker, "report only, clean");
        make_idle(&mut broker, &dirty, &dirty_tree);
        make_stale(&mut broker, &clean);
        disable_dirty_parking(&mut broker);
        assert!(!broker.park_dirty_enabled());

        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let report = pass(&mut broker);
        drop(installed);
        assert_eq!(report.parked, 1, "{report:#?}");
        assert_eq!(report.parked_dirty, 0);
        assert_eq!(report.would_park_dirty, 1, "{report:#?}");
        assert!(!clean_tree.exists());
        assert!(dirty_tree.exists(), "the dirty checkout was not touched");
        assert!(broker.parked_checkout(dirty.id).is_none());
        let counters = recorder.totals().1;
        assert_eq!(counters.get("checkout_park_would_park_dirty"), Some(&1));
        assert_eq!(counters.get("checkout_park_parked_dirty"), None);
        assert_eq!(counters.get("checkout_park_parked"), Some(&1));

        enable_dirty_parking(&mut broker);
        forget_refusals(&mut broker);
        let report = pass(&mut broker);
        assert_eq!(report.parked_dirty, 1, "{report:#?}");
        assert!(!dirty_tree.exists());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A remembered report-only `would_park_dirty` refusal does not outlive
    /// the switch: turning dirty parking on judges the session at once, with
    /// no edit of the remembered refusals, and counts the discard.
    #[test]
    fn turning_dirty_parking_on_ends_the_report_only_refusal_at_once() {
        let (_owner, _storage, mut broker) = fixture();
        let (dirty, dirty_tree) = dirty_session(&mut broker, "switch", "untracked");
        make_idle(&mut broker, &dirty, &dirty_tree);
        disable_dirty_parking(&mut broker);
        assert!(!broker.park_dirty_enabled());
        let first = pass(&mut broker);
        assert_eq!(first.would_park_dirty, 1, "{first:#?}");
        // Remembered: the next pass does not examine it.
        let second = pass(&mut broker);
        assert_eq!(second.skipped_backoff, 1, "{second:#?}");
        assert_eq!(second.examined, 0, "{second:#?}");
        // Same pass count while the switch stays off.
        let report_only: std::collections::BTreeSet<i64> =
            broker.meta_json(CHECKOUT_PARK_REPORT_ONLY_KEY);
        assert!(report_only.contains(&dirty.id), "{report_only:?}");

        enable_dirty_parking(&mut broker);
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let report = pass(&mut broker);
        drop(installed);
        assert_eq!(report.skipped_backoff, 0, "{report:#?}");
        assert_eq!(report.parked_dirty, 1, "{report:#?}");
        assert!(!dirty_tree.exists());
        let counters = recorder.totals().1;
        assert_eq!(
            counters.get("checkout_park_refusal_discarded_switch"),
            Some(&1),
            "{counters:?}"
        );
        let refused: BTreeMap<i64, (i64, i64)> = broker.meta_json(CHECKOUT_PARK_REFUSED_KEY);
        assert!(!refused.contains_key(&dirty.id), "{refused:?}");
        let report_only: std::collections::BTreeSet<i64> =
            broker.meta_json(CHECKOUT_PARK_REPORT_ONLY_KEY);
        assert!(report_only.is_empty(), "{report_only:?}");
    }

    /// A process with its working directory (or an open file) in the checkout
    /// stops the park, however idle the session; one elsewhere does not.
    #[test]
    fn a_live_process_in_the_checkout_blocks_and_one_elsewhere_does_not() {
        let (_owner, _storage, mut broker) = fixture();
        let (inside, inside_tree) = dirty_session(&mut broker, "cwd inside", "unstaged");
        let (elsewhere, elsewhere_tree) = dirty_session(&mut broker, "cwd elsewhere", "unstaged");
        make_idle(&mut broker, &inside, &inside_tree);
        make_idle(&mut broker, &elsewhere, &elsewhere_tree);
        enable_dirty_parking(&mut broker);
        let use_of =
            |path: PathBuf, descriptor: &str, file_type: &str| crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "editor".into(),
                descriptor: descriptor.into(),
                file_type: Some(file_type.into()),
                path,
            };
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(vec![
                use_of(std::fs::canonicalize(&inside_tree).unwrap(), "cwd", "DIR"),
                use_of(
                    std::fs::canonicalize(broker.main_root()).unwrap(),
                    "cwd",
                    "DIR",
                ),
            ]),
        ));
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let report = pass(&mut broker);
        drop(installed);
        assert_eq!(report.parked, 1, "{report:#?}");
        assert_eq!(report.refused.get("process_using_checkout"), Some(&1));
        assert!(inside_tree.exists() && !elsewhere_tree.exists());
        let counters = recorder.totals().1;
        assert_eq!(
            counters.get("checkout_park_hard_stop_process_using_checkout"),
            Some(&1)
        );
        // An open file counts the same.
        let (open, open_tree) = dirty_session(&mut broker, "open file", "unstaged");
        make_idle(&mut broker, &open, &open_tree);
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(vec![use_of(
                std::fs::canonicalize(&open_tree).unwrap().join("base.txt"),
                "5r",
                "REG",
            )]),
        ));
        let report = pass(&mut broker);
        assert_eq!(report.refused.get("process_using_checkout"), Some(&1));
        assert!(open_tree.exists());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A session whose last activity is old but whose checkout shows a recent
    /// reflog entry (somebody committed there) is not parked, even with
    /// enforcement on; one with a quiet reflog is.
    #[test]
    fn recent_reflog_activity_keeps_the_checkout_whatever_the_session_says() {
        let (_owner, _storage, mut broker) = fixture();
        let (busy, busy_tree) = dirty_session(&mut broker, "recent reflog", "unstaged");
        let (quiet, quiet_tree) = dirty_session(&mut broker, "quiet reflog", "unstaged");
        // Everything old but the reflog's newest entry (the commit made by
        // `pushed`, minutes ago).
        age_checkout(&busy_tree, true);
        set_idle_since(&mut broker, &busy, 4);
        make_idle(&mut broker, &quiet, &quiet_tree);
        let since = std::time::SystemTime::now() - Duration::from_secs(3 * 86_400);
        let far = Instant::now() + Duration::from_secs(60);
        assert_eq!(
            super::super::strip_idle::recent_file_activity(&busy_tree, since, far),
            Some("git_reflog")
        );
        assert_eq!(
            super::super::strip_idle::recent_file_activity(&quiet_tree, since, far),
            None
        );
        enable_dirty_parking(&mut broker);
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let report = pass(&mut broker);
        drop(installed);
        assert_eq!(report.parked, 1, "{report:#?}");
        assert_eq!(
            report.refused.get("dirty_not_idle"),
            Some(&1),
            "{report:#?}"
        );
        assert!(busy_tree.exists() && !quiet_tree.exists());
        assert!(broker.parked_checkout(busy.id).is_none());
        // Without the activity check the same session would park.
        forget_refusals(&mut broker);
        neuter_for_test(&[ParkCheck::IdleActivity]);
        let report = pass(&mut broker);
        neuter_for_test(&[]);
        assert_eq!(report.parked_dirty, 1, "{report:#?}");
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A session idle for less than the window is not parked dirty, however
    /// quiet its files.
    #[test]
    fn a_dirty_checkout_is_not_parked_before_three_days() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, tree) = dirty_session(&mut broker, "two days", "unstaged");
        age_checkout(&tree, false);
        set_idle_since(&mut broker, &session, 2);
        enable_dirty_parking(&mut broker);
        let report = pass(&mut broker);
        assert_eq!(report.parked, 0, "{report:#?}");
        assert_eq!(report.refused.get("not_stale"), Some(&1), "{report:#?}");
        assert!(tree.exists());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// Any snapshot refusal is a hard stop: nothing is removed, the reason is
    /// counted under its own name.
    #[test]
    fn a_snapshot_refusal_is_a_hard_stop() {
        let (_owner, _storage, mut broker) = fixture();
        let (nested, nested_tree) = dirty_session(&mut broker, "nested", "unstaged");
        std::fs::create_dir_all(nested_tree.join("vendored")).unwrap();
        git(&nested_tree.join("vendored"), &["init", "-q"]);
        std::fs::write(nested_tree.join("vendored/file.txt"), "inner\n").unwrap();
        let (flagged, flagged_tree) = dirty_session(&mut broker, "flagged", "unstaged");
        git(
            &flagged_tree,
            &["update-index", "--assume-unchanged", "base.txt"],
        );
        make_idle(&mut broker, &nested, &nested_tree);
        make_idle(&mut broker, &flagged, &flagged_tree);
        enable_dirty_parking(&mut broker);
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let report = pass(&mut broker);
        drop(installed);
        assert_eq!(report.parked, 0, "{report:#?}");
        assert_eq!(
            report.refused.get("nested_repository"),
            Some(&1),
            "{report:#?}"
        );
        assert_eq!(report.refused.get("index_flags"), Some(&1), "{report:#?}");
        assert!(nested_tree.exists() && flagged_tree.exists());
        let counters = recorder.totals().1;
        assert_eq!(
            counters.get("checkout_park_hard_stop_nested_repository"),
            Some(&1)
        );
        assert_eq!(
            counters.get("checkout_park_hard_stop_index_flags"),
            Some(&1)
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A sandboxed pass cannot write the snapshot: it parks nothing, and
    /// takes none.
    #[test]
    fn a_sandboxed_pass_parks_nothing() {
        let (_owner, _storage, mut broker) = fixture();
        let (dirty, dirty_tree) = dirty_session(&mut broker, "sandboxed dirty", "unstaged");
        let (clean, clean_tree) = pushed(&mut broker, "sandboxed clean");
        make_idle(&mut broker, &dirty, &dirty_tree);
        make_stale(&mut broker, &clean);
        enable_dirty_parking(&mut broker);
        let report = {
            let _sandboxed = crate::sandbox_context::SandboxedOverride::set(true);
            pass(&mut broker)
        };
        assert_eq!(report, ParkReport::default());
        assert!(dirty_tree.exists() && clean_tree.exists());
        assert!(
            broker
                .repo_handle()
                .resolve_ref(&super::super::snapshot::snapshot_ref(dirty.id))
                .is_none(),
            "no snapshot was taken"
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// Commits made on a detached HEAD are not on the session branch: the park
    /// holds them in its snapshot and the restore puts the checkout back on
    /// `<branch>-restored` at that HEAD.
    #[test]
    fn an_off_branch_head_restores_on_a_restored_branch() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, tree) = pushed(&mut broker, "off branch");
        git(&tree, &["checkout", "-q", "--detach"]);
        std::fs::write(tree.join("only-here.txt"), "committed nowhere else\n").unwrap();
        git(&tree, &["add", "only-here.txt"]);
        git(&tree, &["commit", "-qm", "detached work"]);
        let head = git(&tree, &["rev-parse", "HEAD"]).trim().to_string();
        make_idle(&mut broker, &session, &tree);
        enable_dirty_parking(&mut broker);
        // The checkout is registered detached: the move's identity proof does
        // not apply, so it is the park that proves it.
        neuter_for_test(&[ParkCheck::IdentityProof]);
        let report = pass(&mut broker);
        neuter_for_test(&[]);
        assert_eq!(report.parked_dirty, 1, "{report:#?}");
        let current = broker.store_ref().session(session.id).unwrap();
        assert!(broker.parked_holds_unsaved_work(&current));
        assert_ne!(
            branch_tip(&broker, &session.branch).as_deref(),
            Some(head.as_str())
        );

        let restored = broker.restore_parked_checkout(session.id).unwrap().unwrap();
        let snapshot = restored.snapshot.unwrap().snapshot.unwrap();
        assert!(snapshot.off_branch, "{snapshot:?}");
        assert_eq!(snapshot.status, "restored");
        let name = format!("{}-restored", session.branch);
        assert_eq!(git(&tree, &["rev-parse", "HEAD"]).trim(), head);
        assert_eq!(
            git(&tree, &["symbolic-ref", "--short", "HEAD"]).trim(),
            name
        );
        assert_eq!(branch_tip(&broker, &name).as_deref(), Some(head.as_str()));
        assert_eq!(
            std::fs::read_to_string(tree.join("only-here.txt")).unwrap(),
            "committed nowhere else\n"
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// While the checkout was parked the branch moved on. The saved edits
    /// either apply on the new tip (`base_moved`) or conflict with it
    /// (`snapshot_restore_conflicted`); either way the snapshot ref is kept.
    #[test]
    fn a_branch_that_moved_while_parked_restores_moved_or_conflicted_and_keeps_the_ref() {
        for conflicting in [false, true] {
            let (_owner, _storage, mut broker) = fixture();
            let (session, tree) = pushed(&mut broker, "moved while parked");
            std::fs::write(tree.join("base.txt"), "my edit\n").unwrap();
            make_idle(&mut broker, &session, &tree);
            enable_dirty_parking(&mut broker);
            assert_eq!(pass(&mut broker).parked_dirty, 1);

            // Move the branch from a scratch checkout, as a pull would.
            let scratch = tempfile::tempdir().unwrap();
            let other = scratch.path().join("mover");
            let root = broker.main_root().to_path_buf();
            git(
                &root,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "--detach",
                    other.to_str().unwrap(),
                    &session.branch,
                ],
            );
            let (file, text) = if conflicting {
                ("base.txt", "their edit\n")
            } else {
                ("pulled.txt", "pulled\n")
            };
            std::fs::write(other.join(file), text).unwrap();
            git(&other, &["add", file]);
            git(
                &other,
                &[
                    "-c",
                    "user.name=m",
                    "-c",
                    "user.email=m@m",
                    "commit",
                    "-qm",
                    "moved",
                ],
            );
            let moved = git(&other, &["rev-parse", "HEAD"]).trim().to_string();
            git(
                &root,
                &["worktree", "remove", "--force", other.to_str().unwrap()],
            );
            git(&root, &["branch", "-f", &session.branch, &moved]);

            let restored = broker.restore_parked_checkout(session.id).unwrap().unwrap();
            let snapshot = restored
                .snapshot
                .as_ref()
                .unwrap()
                .snapshot
                .as_ref()
                .unwrap();
            if conflicting {
                assert_eq!(
                    snapshot.status, "snapshot_restore_conflicted",
                    "{snapshot:?}"
                );
                assert!(!snapshot.conflicted.is_empty());
                assert!(snapshot.next_action.is_some());
            } else {
                assert_eq!(snapshot.status, "base_moved", "{snapshot:?}");
                assert!(snapshot.base_moved);
                assert_eq!(
                    std::fs::read_to_string(tree.join("base.txt")).unwrap(),
                    "my edit\n"
                );
                assert!(tree.join("pulled.txt").exists());
            }
            assert!(
                restored
                    .lines(session.id)
                    .iter()
                    .any(|line| line.contains("WARNING")),
            );
            assert!(
                broker
                    .repo_handle()
                    .resolve_ref(&super::super::snapshot::snapshot_ref(session.id))
                    .is_some(),
                "the snapshot ref is kept"
            );
            crate::session_holder::set_process_use_snapshot_for_tests(None);
        }
    }

    /// Parking never releases an explicit lease or claim, and the implicit
    /// leases stay as recorded while the checkout is away; an unexpired
    /// explicit lease defers a clean park only before the idle window.
    #[test]
    fn parking_keeps_every_lease_and_the_idle_window_outranks_an_explicit_one() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, tree) = dirty_session(&mut broker, "leases", "unstaged");
        let now = crate::clock::epoch_ms();
        broker
            .store()
            .connection()
            .execute(
                "INSERT INTO leases (session_id, path, kind, created_at, expires_at) VALUES \
                 (?1, 'src/', 'explicit', ?2, NULL), (?1, 'base.txt', 'implicit', ?2, NULL)",
                rusqlite::params![session.id, now],
            )
            .unwrap();
        let lease_rows = |broker: &crate::Broker| -> Vec<(String, String, Option<i64>)> {
            let connection = broker.store_ref().connection();
            let mut statement = connection
                .prepare("SELECT path, kind, released_at FROM leases WHERE session_id = ?1 ORDER BY path")
                .unwrap();
            statement
                .query_map([session.id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        let before = lease_rows(&broker);
        assert_eq!(before.len(), 2);
        // Stale for hours with an explicit lease: deferred.
        make_stale(&mut broker, &session);
        assert_eq!(judge(&broker, session.id), Err(ParkRefusal::ExplicitLease));
        // Idle past the window: parked, leases untouched.
        make_idle(&mut broker, &session, &tree);
        enable_dirty_parking(&mut broker);
        assert_eq!(pass(&mut broker).parked_dirty, 1);
        assert_eq!(lease_rows(&broker), before);
        broker.refresh_leases().unwrap();
        assert_eq!(
            lease_rows(&broker),
            before,
            "a refresh leaves them as they were"
        );
        broker.restore_parked_checkout(session.id).unwrap().unwrap();
        assert_eq!(lease_rows(&broker), before);
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// Parking dirty is more than parking clean: the park's own record keeps
    /// the old shape for a clean one.
    #[test]
    fn a_clean_park_records_no_snapshot_and_restores_without_one() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, tree) = stale_pushed(&mut broker, "clean record");
        assert_eq!(pass(&mut broker).parked, 1);
        let record = broker.parked_checkout(session.id).unwrap();
        assert_eq!(record.snapshot, None);
        let current = broker.store_ref().session(session.id).unwrap();
        assert!(!broker.parked_holds_unsaved_work(&current));
        assert!(broker.parked_head(&current).is_some());
        let restored = broker.restore_parked_checkout(session.id).unwrap().unwrap();
        assert_eq!(restored.source, "the local branch");
        assert!(restored.snapshot.is_none());
        assert!(tree.exists());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    fn discard_events(broker: &crate::Broker, session_id: i64) -> i64 {
        broker
            .store_ref()
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM events WHERE session_id = ?1 AND kind = ?2 \
                 AND payload_json LIKE '%unsaved work in%'",
                rusqlite::params![session_id, crate::events::BROKER_SESSION_ABANDONED_UNPUSHED],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn parked_dirty(broker: &mut crate::Broker, label: &str) -> crate::Session {
        let (session, tree) = dirty_session(broker, label, "untracked");
        make_idle(broker, &session, &tree);
        enable_dirty_parking(broker);
        assert_eq!(pass(broker).parked_dirty, 1);
        session
    }

    /// `finish`, `close` and `cleanup` of a session parked with unsaved work
    /// refuse as a present dirty checkout does, naming the snapshot; the
    /// explicit discard closes it, is recorded, and leaves the ref alone.
    #[test]
    fn finish_close_and_cleanup_refuse_a_dirty_park_until_the_work_is_discarded() {
        let (_owner, _storage, mut broker) = fixture();
        let session = parked_dirty(&mut broker, "dirty close");
        let snapshot = super::super::snapshot::snapshot_ref(session.id);

        let report = broker.finish(session.id).unwrap();
        assert!(!report.closed, "{report:#?}");
        assert!(
            report.warnings.iter().any(|warning| {
                warning.contains("uncommitted changes") && warning.contains(&snapshot)
            }),
            "{report:#?}"
        );
        assert!(
            report
                .next_commands
                .iter()
                .any(|command| command.contains("--abandon")),
            "{report:#?}"
        );
        assert!(matches!(
            broker.close(session.id),
            Err(crate::BrokerOpError::DirtyWorktree { .. })
        ));
        assert!(matches!(
            broker.cleanup(session.id, false),
            Err(crate::BrokerOpError::DirtyWorktree { .. })
        ));
        assert!(is_open(&broker, session.id));
        assert!(broker.parked_checkout(session.id).is_some());
        assert_eq!(discard_events(&broker, session.id), 0);

        // `cleanup --force` is the explicit discard of that command, recorded
        // only when the cleanup it allowed succeeds.
        let forced = broker.cleanup(session.id, true);
        assert!(
            !matches!(forced, Err(crate::BrokerOpError::DirtyWorktree { .. })),
            "{forced:?}"
        );
        // A cleanup that did not close anything (an open session is not a
        // cleanup candidate) records no discard: the work is still parked.
        assert_eq!(discard_events(&broker, session.id), 0);
        assert!(broker.parked_checkout(session.id).is_some());

        let report = broker
            .finish_abandoning_unpushed(session.id, crate::FinishOptions::default(), "not wanted")
            .unwrap();
        assert!(report.closed, "{report:#?}");
        assert_eq!(discard_events(&broker, session.id), 1);
        assert!(
            broker.repo_handle().resolve_ref(&snapshot).is_some(),
            "the ref is left to its 30-day expiry"
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A restore from the snapshot that fails outright removes the checkout
    /// and the branch it created (the session branch it recreated), and never
    /// a branch that was already there.
    #[test]
    fn a_failed_snapshot_restore_deletes_only_the_branch_it_created() {
        for branch_deleted_first in [true, false] {
            let (_owner, _storage, mut broker) = fixture();
            let session = parked_dirty(&mut broker, "failed restore");
            let tree = PathBuf::from(&session.worktree_path);
            let root = broker.main_root().to_path_buf();
            if branch_deleted_first {
                git(&root, &["branch", "-D", &session.branch]);
                assert!(branch_tip(&broker, &session.branch).is_none());
            }
            super::super::retire::FAIL_SNAPSHOT_RESTORE.with(|cell| cell.set(true));
            let error = broker.restore_parked_checkout(session.id).unwrap_err();
            super::super::retire::FAIL_SNAPSHOT_RESTORE.with(|cell| cell.set(false));

            assert!(
                error.to_string().contains("snapshot_restore_failed"),
                "{error}"
            );
            assert!(!tree.exists(), "the checkout it made is removed");
            assert_eq!(
                branch_tip(&broker, &session.branch).is_some(),
                !branch_deleted_first,
                "a branch the restore created goes; one that was there stays"
            );
            assert!(broker.parked_checkout(session.id).is_some());
            assert!(
                broker
                    .repo_handle()
                    .resolve_ref(&super::super::snapshot::snapshot_ref(session.id))
                    .is_some()
            );
            // The next restore succeeds from the same snapshot.
            let restored = broker.restore_parked_checkout(session.id).unwrap().unwrap();
            assert!(restored.snapshot.is_some());
            crate::session_holder::set_process_use_snapshot_for_tests(None);
        }
    }

    /// `close --abandon` is the same discard.
    #[test]
    fn close_abandoning_discards_a_dirty_park_on_the_record() {
        let (_owner, _storage, mut broker) = fixture();
        let session = parked_dirty(&mut broker, "dirty abandon");
        broker
            .close_abandoning_unpushed(session.id, "not wanted")
            .unwrap();
        assert!(!is_open(&broker, session.id));
        assert_eq!(discard_events(&broker, session.id), 1);
        assert!(
            broker
                .repo_handle()
                .resolve_ref(&super::super::snapshot::snapshot_ref(session.id))
                .is_some()
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A restore whose snapshot ref is not the one the park recorded (moved
    /// or gone) creates nothing and keeps the record.
    #[test]
    fn a_restore_with_a_changed_snapshot_ref_keeps_the_record() {
        for gone in [false, true] {
            let (_owner, _storage, mut broker) = fixture();
            let session = parked_dirty(&mut broker, "ref changed");
            let tree = PathBuf::from(&session.worktree_path);
            let reference = super::super::snapshot::snapshot_ref(session.id);
            if gone {
                git(broker.main_root(), &["update-ref", "-d", &reference]);
            } else {
                let base = git(broker.main_root(), &["rev-parse", "HEAD"])
                    .trim()
                    .to_string();
                git(broker.main_root(), &["update-ref", &reference, &base]);
            }
            let restored = broker.restore_parked_checkout(session.id);
            assert!(restored.is_err(), "gone: {gone}");
            assert!(broker.parked_checkout(session.id).is_some());
            assert!(!tree.exists());
            crate::session_holder::set_process_use_snapshot_for_tests(None);
        }
    }

    /// The parked-record cap evicts clean records first and never a dirty
    /// one; when only dirty ones remain nothing new is recorded.
    #[test]
    fn the_record_cap_never_evicts_a_dirty_record() {
        let record = |dirty: bool| ParkedCheckout {
            branch: "b".into(),
            head: "h".into(),
            path: "p".into(),
            parked_at_ms: 0,
            snapshot: dirty.then(|| "e".to_string()),
        };
        let mut stored = BTreeMap::new();
        assert!(insert_parked_bounded(&mut stored, 1, record(true), 3));
        assert!(insert_parked_bounded(&mut stored, 2, record(false), 3));
        assert!(insert_parked_bounded(&mut stored, 3, record(false), 3));
        assert!(insert_parked_bounded(&mut stored, 4, record(false), 3));
        assert_eq!(stored.keys().copied().collect::<Vec<_>>(), vec![1, 3, 4]);
        assert!(insert_parked_bounded(&mut stored, 5, record(true), 3));
        assert!(insert_parked_bounded(&mut stored, 6, record(true), 3));
        assert_eq!(stored.keys().copied().collect::<Vec<_>>(), vec![1, 5, 6]);
        assert!(!insert_parked_bounded(&mut stored, 7, record(false), 3));
        assert_eq!(stored.keys().copied().collect::<Vec<_>>(), vec![1, 5, 6]);
        // An existing record is replaced, never refused.
        assert!(insert_parked_bounded(&mut stored, 5, record(true), 3));
    }

    // ---- Checkout lifecycle phase 6: reuse by default ------------------

    const WIDGET_TASK: &str = "Fix the widget parser overflow bug";
    const AGENT: &str = "Reuse Agent <reuse@example.invalid>";
    const TAB: &str = "tab-one";

    fn label(broker: &mut crate::Broker, session: &crate::Session, identity: &str, tab: &str) {
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET agent_identity = ?1, tab_name = ?2 WHERE id = ?3",
                rusqlite::params![identity, tab, session.id],
            )
            .unwrap();
    }

    fn reuse_request<'a>(
        task: &'a str,
        identity: Option<&'a str>,
        tab: Option<&'a str>,
        pull_request: Option<i64>,
        caller: &'a crate::session_holder::Caller,
        table: Option<&'a crate::session_holder::ProcessTable>,
    ) -> crate::StartReuseRequest<'a> {
        crate::StartReuseRequest {
            task,
            pull_request,
            agent_identity: identity,
            tab_name: tab,
            caller,
            table,
        }
    }

    /// The plan for a caller of tab `TAB` and identity `AGENT` whose holders
    /// are all gone (an empty process table).
    fn reuse_plan(broker: &mut crate::Broker, task: &str) -> crate::StartReusePlan {
        reuse_plan_with(broker, task, Some(AGENT), Some(TAB), None)
    }

    fn reuse_plan_with(
        broker: &mut crate::Broker,
        task: &str,
        identity: Option<&str>,
        tab: Option<&str>,
        pull_request: Option<i64>,
    ) -> crate::StartReusePlan {
        let table = crate::session_holder::ProcessTable::parse("");
        let caller = crate::session_holder::Caller::Unidentified;
        broker.plan_start_reuse(&reuse_request(
            task,
            identity,
            tab,
            pull_request,
            &caller,
            Some(&table),
        ))
    }

    /// A session of `identity` and `tab` for `task`; `settle` makes it wait.
    fn parked_for(
        broker: &mut crate::Broker,
        task: &str,
        identity: &str,
        tab: &str,
    ) -> (crate::Session, PathBuf) {
        let (session, tree) = pushed(broker, task);
        label(broker, &session, identity, tab);
        (session, tree)
    }

    /// Stale for days with a holder that is gone, after every session exists
    /// (starting one refreshes the others' status).
    fn settle(broker: &mut crate::Broker, sessions: &[&(crate::Session, PathBuf)]) {
        for (session, tree) in sessions {
            age_checkout(tree, false);
            make_stale(broker, session);
            set_idle_since(broker, session, 4);
            broker
                .store()
                .connection()
                .execute(
                    "UPDATE sessions SET status = 'stale' WHERE id = ?1",
                    rusqlite::params![session.id],
                )
                .unwrap();
        }
    }

    /// A parked session of this tab with the same task: the plan reuses it,
    /// and the reuse restores its checkout from the park.
    #[test]
    fn a_start_reuses_the_one_matching_parked_session_and_restores_it() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, tree) = stale_pushed(&mut broker, WIDGET_TASK);
        label(&mut broker, &session, AGENT, TAB);
        assert_eq!(pass(&mut broker).parked, 1);
        assert!(!tree.exists(), "the checkout is parked");

        let plan = reuse_plan(&mut broker, "fix the WIDGET parser overflow bug!");
        let candidate = plan
            .reuse
            .clone()
            .expect("one strong owned match is reused");
        assert_eq!(candidate.session_id, session.id);
        assert!(candidate.parked && candidate.holder_gone && candidate.strong);
        assert_eq!(candidate.owner, Some("tab"));
        assert_eq!(candidate.reason, crate::DuplicateWorkReason::SameTask);
        assert!(plan.suggestions.is_empty());
        assert_eq!(plan.duplicate_candidates, 1);

        let path = PathBuf::from(&candidate.worktree_path);
        assert!(broker.recreate_retired_checkout(&path).unwrap());
        let report = broker
            .adopt_with_options_and_context(
                &path,
                Some(WIDGET_TASK),
                crate::AdoptOptions::new(crate::AdoptMode::Reuse),
                Some(AGENT),
                crate::SessionContext::default(),
            )
            .unwrap();
        assert_eq!(report.outcome, crate::AdoptOutcome::Reused);
        assert_eq!(report.session.id, session.id);
        assert!(tree.join(format!("work-{}.txt", session.id)).exists());
        assert!(is_open(&broker, session.id));
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A stale session whose holder is gone, from this tab, is reused even
    /// with its checkout present.
    #[test]
    fn a_gone_holder_and_a_stale_session_is_reused() {
        let (_owner, _storage, mut broker) = fixture();
        let one = parked_for(&mut broker, WIDGET_TASK, AGENT, TAB);
        settle(&mut broker, &[&one]);
        let plan = reuse_plan(&mut broker, WIDGET_TASK);
        let candidate = plan.reuse.expect("reused");
        assert_eq!(candidate.session_id, one.0.id);
        assert!(!candidate.parked);
        assert_eq!(candidate.status, crate::SessionStatus::Stale);
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// Two sessions of this tab match: nothing is reused, both are named.
    #[test]
    fn two_matching_sessions_are_a_suggestion_and_no_reuse() {
        let (_owner, _storage, mut broker) = fixture();
        let first = parked_for(&mut broker, WIDGET_TASK, AGENT, TAB);
        let second = parked_for(&mut broker, WIDGET_TASK, AGENT, TAB);
        settle(&mut broker, &[&first, &second]);
        let (first, second) = (first.0, second.0);
        let plan = reuse_plan(&mut broker, WIDGET_TASK);
        assert!(plan.reuse.is_none(), "{plan:#?}");
        let mut ids: Vec<_> = plan.suggestions.iter().map(|c| c.session_id).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec![first.id, second.id]);
        assert!(plan.suggestion_reason.is_some());
        assert_eq!(plan.duplicate_candidates, 2);
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// Another agent's session (other identity and tab) is counted as a
    /// duplicate candidate but never reused or suggested. The same identity
    /// with a different, gone holder and no tab match is only suggested.
    #[test]
    fn another_agents_session_is_never_reused() {
        let (_owner, _storage, mut broker) = fixture();
        let other = parked_for(
            &mut broker,
            WIDGET_TASK,
            "Someone Else <else@example.invalid>",
            "tab-two",
        );
        settle(&mut broker, &[&other]);
        let plan = reuse_plan(&mut broker, WIDGET_TASK);
        assert!(
            plan.reuse.is_none() && plan.suggestions.is_empty(),
            "{plan:#?}"
        );
        assert_eq!(plan.duplicate_candidates, 1);
        let plan = reuse_plan_with(&mut broker, WIDGET_TASK, None, None, None);
        assert!(plan.reuse.is_none() && plan.suggestions.is_empty());

        // Same identity, another tab, a different gone holder: suggested only.
        let plan = reuse_plan_with(
            &mut broker,
            WIDGET_TASK,
            Some("Someone Else <else@example.invalid>"),
            Some(TAB),
            None,
        );
        assert!(plan.reuse.is_none(), "{plan:#?}");
        assert_eq!(plan.suggestions.len(), 1);
        assert_eq!(plan.suggestions[0].owner, Some("agent_identity"));
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A session with no recorded holder is not reused (it may be held by a
    /// process that never registered); it is suggested.
    #[test]
    fn an_unbound_holder_is_not_reused() {
        let (_owner, _storage, mut broker) = fixture();
        let one = parked_for(&mut broker, WIDGET_TASK, AGENT, TAB);
        age_checkout(&one.1, false);
        set_idle_since(&mut broker, &one.0, 4);
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET status = 'stale' WHERE id = ?1",
                rusqlite::params![one.0.id],
            )
            .unwrap();
        let plan = reuse_plan(&mut broker, WIDGET_TASK);
        assert!(plan.reuse.is_none(), "{plan:#?}");
        assert_eq!(plan.suggestions.len(), 1);
        assert!(!plan.suggestions[0].holder_gone);
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A session another live agent holds is neither reused nor suggested;
    /// one the caller itself holds (a subagent or fork shares the holder) is
    /// only suggested, however long it has waited.
    #[test]
    fn a_session_held_by_a_live_agent_is_never_reused() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, tree) = pushed(&mut broker, WIDGET_TASK);
        label(&mut broker, &session, AGENT, TAB);
        make_idle(&mut broker, &session, &tree);
        let table = crate::session_holder::ProcessTable::snapshot().expect("process table");
        let me = table
            .process(i64::from(std::process::id()))
            .expect("this process is listed");
        broker
            .store()
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(session.id),
                Some(&crate::events::session_holder_bound_payload(
                    &me, "fixture", None,
                )),
            )
            .unwrap();
        let unidentified = crate::session_holder::Caller::Unidentified;
        let plan = broker.plan_start_reuse(&reuse_request(
            WIDGET_TASK,
            Some(AGENT),
            Some(TAB),
            None,
            &unidentified,
            Some(&table),
        ));
        assert!(
            plan.reuse.is_none() && plan.suggestions.is_empty(),
            "{plan:#?}"
        );
        assert_eq!(plan.duplicate_candidates, 1);
        let plan = broker.plan_start_reuse(&reuse_request(
            WIDGET_TASK,
            Some(AGENT),
            Some(TAB),
            None,
            &unidentified,
            None,
        ));
        assert!(
            plan.reuse.is_none() && plan.suggestions.is_empty(),
            "{plan:#?}"
        );

        // The caller itself holding it: a Caller-held waiting session is
        // suggested, never reused.
        let caller = crate::session_holder::Caller::Agent(me);
        let plan = broker.plan_start_reuse(&reuse_request(
            WIDGET_TASK,
            None,
            None,
            None,
            &caller,
            Some(&table),
        ));
        assert!(plan.reuse.is_none(), "{plan:#?}");
        assert_eq!(
            plan.suggestions
                .iter()
                .map(|candidate| (candidate.session_id, candidate.owner))
                .collect::<Vec<_>>(),
            vec![(session.id, Some("holder"))]
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A merely idle session is never reused, even with a gone holder.
    #[test]
    fn an_idle_session_does_not_qualify() {
        let candidate = |status, parked| crate::StartReuseCandidate {
            session_id: 1,
            worktree_path: String::new(),
            status,
            parked,
            reason: crate::DuplicateWorkReason::SameTask,
            pull_request: None,
            owner: Some("tab"),
            strong: true,
            holder_gone: true,
        };
        assert!(!candidate(crate::SessionStatus::Idle, false).reusable());
        assert!(candidate(crate::SessionStatus::Stale, false).reusable());
        assert!(candidate(crate::SessionStatus::Idle, true).reusable());
    }

    /// An active session is not waiting: it is never a candidate to reuse.
    #[test]
    fn an_active_session_is_not_reused() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, _tree) = pushed(&mut broker, WIDGET_TASK);
        label(&mut broker, &session, AGENT, TAB);
        let plan = reuse_plan(&mut broker, WIDGET_TASK);
        assert!(
            plan.reuse.is_none() && plan.suggestions.is_empty(),
            "{plan:#?}"
        );
        assert_eq!(plan.duplicate_candidates, 0);
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A shared file path is a weak match, and a PR number merely written in
    /// the task is suggest-only.
    #[test]
    fn a_weak_match_and_a_pr_mention_are_suggestions() {
        let (_owner, _storage, mut broker) = fixture();
        let weak = parked_for(&mut broker, "Repair docs/guide.md headings", AGENT, TAB);
        settle(&mut broker, &[&weak]);
        let plan = reuse_plan(&mut broker, "Reflow docs/guide.md tables");
        assert!(plan.reuse.is_none(), "{plan:#?}");
        assert_eq!(plan.suggestions.len(), 1);
        crate::session_holder::set_process_use_snapshot_for_tests(None);

        let (_owner, _storage, mut broker) = fixture();
        let pr = parked_for(&mut broker, "Resolve conflicts on PR #4242", AGENT, TAB);
        settle(&mut broker, &[&pr]);
        let plan = reuse_plan(&mut broker, "Address review findings on PR #4242");
        assert!(plan.reuse.is_none(), "a mention is not a PR: {plan:#?}");
        assert_eq!(plan.suggestions.len(), 1);
        // An explicitly named PR is.
        let plan = reuse_plan_with(
            &mut broker,
            "Address review findings on PR #4242",
            Some(AGENT),
            Some(TAB),
            Some(4242),
        );
        assert_eq!(
            plan.reuse.map(|candidate| candidate.session_id),
            Some(pr.0.id)
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// The churn record counts per UTC day and the status summary reads it.
    #[test]
    fn churn_events_are_counted_for_status() {
        use crate::session_churn::{ChurnEvent, record, record_prepare, view};
        let (_owner, _storage, mut broker) = fixture();
        assert!(view(broker.store_ref()).is_none());
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        record(broker.store_ref(), ChurnEvent::StartNew);
        record(broker.store_ref(), ChurnEvent::StartNew);
        record(broker.store_ref(), ChurnEvent::StartReuseHit);
        record(broker.store_ref(), ChurnEvent::StartDuplicateCandidate);
        record_prepare(broker.store_ref(), Duration::from_millis(40));
        record_prepare(broker.store_ref(), Duration::from_millis(10));
        drop(installed);
        let churn = view(broker.store_ref()).expect("recorded");
        assert_eq!(churn.today.counts["session_start_new"], 2);
        assert_eq!(churn.today.counts["session_start_reuse_hit"], 1);
        assert_eq!(churn.today.counts["session_start_duplicate_candidate"], 1);
        assert_eq!(churn.today.prepare_count, 2);
        assert_eq!(churn.today.prepare_ms_total, 50);
        assert_eq!(churn.today.prepare_ms_max, 40);
        assert_eq!(churn.last_7_days.counts["session_start_new"], 2);
        let counters = recorder.totals().1;
        assert_eq!(counters.get("session_start_new"), Some(&2));
        assert_eq!(counters.get("session_start_reuse_hit"), Some(&1));
        // It rides the status view.
        let json =
            serde_json::to_value(broker.status_brief(crate::clock::epoch_ms()).unwrap()).unwrap();
        assert_eq!(
            json["session_churn"]["today"]["counts"]["session_start_new"],
            2
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }
}
