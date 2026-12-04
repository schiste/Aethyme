//! Park the checkout of a stale open session whose work is on the remote.
//!
//! A stale session is often kept on purpose (an unmerged pull request, work
//! someone may resume), yet its checkout is reconstructible from the pushed
//! branch. On the busiest repository 613 registered worktrees against 37
//! active or idle sessions made every `git worktree list`, `status` and
//! `for-each-ref` call, and every gc pass, pay for the 416 stale ones.
//!
//! Parking frees the worktree and keeps the session open. It is one step of
//! the retirement run ([`Broker::park_stale_checkouts`], after the idle
//! strip), under the same pacing, lifecycle claim and trash path as a
//! closed checkout's retirement: the checkout is moved into the pool's
//! private trash by `remove_checkout_through_trash` and the host deleter
//! unlinks it later; nothing is deleted inline. The session branch ref is
//! kept.
//!
//! A checkout is parked only when all of these hold (judged by
//! [`Broker::park_verdict`], cheapest first; each refusal has its own
//! counter, `checkout_park_refused_<reason>`):
//!
//! - the session is open and spawned, recorded stale, and its holder was seen
//!   gone for longer than the stale grace (`not_stale`);
//! - no running or unknown coordinated operation or gate, no start holding
//!   the folder, no other open session using the path;
//! - no process has its working directory or an open file in the checkout,
//!   by a complete open-file observation (`process_using_checkout`);
//! - the checkout's HEAD, the session branch and the branch as the remote
//!   holds it now (`ls-remote`, never the tracking ref) are the same commit
//!   (`head_unpushed`, `head_diverged`);
//! - nothing is staged, unstaged or untracked, no stash was made on the
//!   branch, no merge, rebase, cherry-pick, revert or bisect is in progress
//!   (the abandonment rule, [`Broker::abandonment_safety_check`]);
//! - every ignored path is catalogued regenerable output (the closed
//!   checkout's proof 3, `unclean_reason`: `[cleanup] regenerable` and the
//!   dependency, venv and build directories the strip pass treats as
//!   disposable), otherwise `ignored_not_regenerable`.
//!
//! The parked state is recorded in the broker meta table (no schema change:
//! JSON session id to branch, HEAD and path) before the move and rolled back
//! if the checkout did not move. Restore is
//! [`Broker::restore_parked_checkout`]: under the lifecycle claim it checks
//! the branch out again at the recorded path (from the local branch, else
//! the remote-tracking branch, else the recorded commit), verifies the HEAD,
//! flags the preparation stale (regenerable directories are not kept) and
//! clears the record. The session commands that need a checkout restore on
//! their own ([`command_restores_parked_checkout`]); `start --reuse` goes
//! through `recreate_retired_checkout`. A parked session judged landed or
//! abandoned closes without a checkout: the retirement lap records it cleaned
//! from its trash tombstone, and the parked record is dropped as soon as the
//! session is no longer open.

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
/// The bound of the one `ls-remote --heads` a pass makes before it examines
/// any candidate, apart from the pass's deadline (which the verdicts of the
/// pass spend).
const PARK_REMOTE_BATCH_BUDGET: Duration = Duration::from_secs(20);

/// The remote's branches, as the pass's one listing read them.
pub(crate) enum RemoteHeads {
    /// Branch name to the commit the remote holds.
    Listed(BTreeMap<String, String>),
    /// The listing failed or timed out: every candidate that reaches its
    /// pushed proof is `not_examined` (cause `ls_remote_batch`), never asked
    /// one by one.
    Failed,
}
/// The fingerprint of the note left for a parked session.
pub(crate) const PARK_NOTE_FINGERPRINT: &str = "checkout-parked";

/// What was recorded when a checkout was parked.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ParkedCheckout {
    pub branch: String,
    /// The commit the checkout, the branch and the remote branch shared.
    pub head: String,
    /// The checkout's path, where a restore recreates it.
    pub path: String,
    pub parked_at_ms: i64,
}

/// What one park pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ParkReport {
    pub examined: usize,
    pub parked: usize,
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
    InProgress,
    Stash,
    Dirty,
    Untracked,
    HeadUnpushed,
    HeadDiverged,
    IgnoredNotRegenerable,
    NotExamined,
    LifecycleBusy,
    Changed,
    CheckoutBusy,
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
            Self::InProgress => "in_progress",
            Self::Stash => "stash",
            Self::Dirty => "dirty",
            Self::Untracked => "untracked",
            Self::HeadUnpushed => "head_unpushed",
            Self::HeadDiverged => "head_diverged",
            Self::IgnoredNotRegenerable => "ignored_not_regenerable",
            Self::NotExamined => "not_examined",
            Self::LifecycleBusy => "lifecycle_busy",
            Self::Changed => "changed",
            Self::CheckoutBusy => "checkout_busy",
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
            Self::InProgress => "checkout_park_refused_in_progress",
            Self::Stash => "checkout_park_refused_stash",
            Self::Dirty => "checkout_park_refused_dirty",
            Self::Untracked => "checkout_park_refused_untracked",
            Self::HeadUnpushed => "checkout_park_refused_head_unpushed",
            Self::HeadDiverged => "checkout_park_refused_head_diverged",
            Self::IgnoredNotRegenerable => "checkout_park_refused_ignored_not_regenerable",
            Self::NotExamined => "checkout_park_refused_not_examined",
            Self::LifecycleBusy => "checkout_park_refused_lifecycle_busy",
            Self::Changed => "checkout_park_refused_changed",
            Self::CheckoutBusy => "checkout_park_refused_checkout_busy",
            Self::TrashRefused => "checkout_park_refused_trash_refused",
            Self::WorktreeState => "checkout_park_refused_worktree_state",
        }
    }

    /// A refusal that outlasts a pass and is not asked again for
    /// [`PARK_REFUSAL_BACKOFF_MS`] unless the session's activity moves;
    /// every other refusal is judged again at the next pass.
    const fn lasting(self) -> bool {
        matches!(
            self,
            Self::NotOwned
                | Self::CheckoutMissing
                | Self::InProgress
                | Self::Stash
                | Self::Dirty
                | Self::Untracked
                | Self::HeadUnpushed
                | Self::HeadDiverged
                | Self::IgnoredNotRegenerable
                | Self::WorktreeState
        )
    }
}

/// One check of the rule that a test can skip (the abandonment rule's own
/// checks are neutered through `abandonment_safety::SafetyCheck`).
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParkCheck {
    Stale,
    Operation,
    ProcessUse,
    Pushed,
    Ignored,
    WorktreeState,
    AcceptExisting,
    BranchCleanup,
    IdentityProof,
    MoveBudget,
    ClaimRemoteRecheck,
}

#[cfg(test)]
thread_local! {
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
    Pushed,
    Ignored,
    WorktreeState,
    AcceptExisting,
    BranchCleanup,
    IdentityProof,
    MoveBudget,
    ClaimRemoteRecheck,
}

#[cfg(not(test))]
const fn neutered(_check: ParkCheck) -> bool {
    false
}

/// What a judgement proved: the commit all three tips share.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParkPlan {
    pub head: String,
    pub worktree: PathBuf,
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
}

impl ParkRestore {
    /// The lines printed after a restore.
    pub(crate) fn lines(&self, session_id: i64) -> Vec<String> {
        let mut lines = vec![format!(
            "Restored the parked checkout of session {session_id} at {} from {} (HEAD {}).",
            self.path.display(),
            self.source,
            self.head
        )];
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

/// The remote tip of the session branch next to the local tips.
enum PushedProof {
    Pushed,
    Unpushed,
    Diverged,
}

impl Broker {
    /// The parked record of `session_id`, if its checkout is parked.
    pub(crate) fn parked_checkout(&self, session_id: i64) -> Option<ParkedCheckout> {
        parked_checkout_in(self.store_ref(), session_id)
    }

    /// The commit a parked session's checkout was parked at, while its
    /// checkout is absent and the kept branch still holds that commit: the
    /// auto-close lanes judge a parked session by it instead of by a
    /// checkout's HEAD. `None` for any other session.
    pub(crate) fn parked_head(&self, session: &Session) -> Option<String> {
        if !std::fs::symlink_metadata(&session.worktree_path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            return None;
        }
        let parked = self.parked_checkout(session.id)?;
        let tip = self
            .repo_handle()
            .resolve_ref(&format!("refs/heads/{}", parked.branch))?;
        (parked.path == session.worktree_path
            && parked.branch == session.branch
            && tip == parked.head)
            .then_some(parked.head)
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
        };
        self.update_meta_json(
            CHECKOUT_PARKED_KEY,
            |stored: &mut BTreeMap<i64, ParkedCheckout>| {
                stored.insert(session_id, record.clone());
            },
        )
        .unwrap();
        self.repo
            .worktree_remove_registered(Path::new(&session.worktree_path), true)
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

    /// Every parked session.
    pub(crate) fn parked_checkouts(&self) -> BTreeMap<i64, ParkedCheckout> {
        self.meta_json(CHECKOUT_PARKED_KEY)
    }

    /// Park the checkouts of stale open sessions whose work is on the remote,
    /// oldest activity first, at most `cap` parks and [`EXAMINED_PER_PASS`]
    /// examinations, until `deadline`, with the evidence of `run` (one
    /// open-file observation for the whole pass). See the module
    /// documentation for the rules.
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
                    && session.status == crate::SessionStatus::Stale
                    && !parked.contains_key(&session.id)
            })
            .collect();
        if candidates.is_empty() {
            crate::phase_telemetry::add("checkout_park_nothing_to_examine", Duration::ZERO);
            return report;
        }
        candidates.sort_by_key(|session| (session.last_activity_at, session.id));
        let refused_before: BTreeMap<i64, (i64, i64)> = self.meta_json(CHECKOUT_PARK_REFUSED_KEY);
        let mut newly_refused: BTreeMap<i64, (i64, i64)> = BTreeMap::new();
        let mut cleared: Vec<i64> = Vec::new();
        let mut table: Option<Option<crate::session_holder::ProcessTable>> = None;
        let any_to_examine = candidates.iter().any(|session| {
            !refused_before
                .get(&session.id)
                .is_some_and(|(activity, at)| {
                    *activity == session.last_activity_at
                        && now_ms.saturating_sub(*at) < PARK_REFUSAL_BACKOFF_MS
                })
        });
        // One listing for the pass, before any candidate is examined; none
        // when every candidate is skipped by its backoff.
        let remote = if any_to_examine {
            self.park_remote_listing()
        } else {
            RemoteHeads::Failed
        };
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
            match self.park_checkout(session, run, &mut table, &remote, checkout_deadline, now_ms) {
                Ok(()) => {
                    report.parked += 1;
                    cleared.push(session.id);
                    crate::phase_telemetry::add("checkout_park_parked", Duration::ZERO);
                }
                Err(refusal) => {
                    *report.refused.entry(refusal.code()).or_default() += 1;
                    crate::phase_telemetry::add(refusal.counter(), Duration::ZERO);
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
                "skipped_backoff": report.skipped_backoff,
                "refused": report.refused,
                "more_remaining": report.more_remaining,
            }),
        );
        report
    }

    /// Judge, then park, one session's checkout.
    fn park_checkout(
        &mut self,
        session: &Session,
        run: &mut super::retire::RetireRun,
        table: &mut Option<Option<crate::session_holder::ProcessTable>>,
        remote: &RemoteHeads,
        deadline: Instant,
        now_ms: i64,
    ) -> Result<(), ParkRefusal> {
        let _git_deadline = crate::git::limit_git_until(deadline);
        let plan = self.park_verdict(session, run, table, remote, deadline, now_ms)?;
        // Before the claimed half, under its own budget: the move keeps the
        // whole of its 30 s.
        self.snapshot_before_removal_within(
            session,
            &plan.worktree,
            super::snapshot::lap_budget(deadline),
        );
        self.park_move(session, &plan, run, deadline)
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

    /// Whether `session`'s checkout may be parked now, without changing
    /// anything: the proofs of the module documentation, cheapest first.
    pub(crate) fn park_verdict(
        &self,
        session: &Session,
        run: &mut super::retire::RetireRun,
        table: &mut Option<Option<crate::session_holder::ProcessTable>>,
        remote: &RemoteHeads,
        deadline: Instant,
        now_ms: i64,
    ) -> Result<ParkPlan, ParkRefusal> {
        let _span = crate::phase_telemetry::span("checkout_park_verdict");
        // Recorded stale, holder gone past the stale grace.
        if !neutered(ParkCheck::Stale) {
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
        if self.trash_pool_for(session, &worktree).is_none() {
            return Err(ParkRefusal::NotOwned);
        }
        if !neutered(ParkCheck::WorktreeState) && has_per_worktree_state(&worktree) {
            return Err(ParkRefusal::WorktreeState);
        }
        if !neutered(ParkCheck::Operation) {
            match self.session_operations_unresolved_ignoring_dead_receipts(session.id) {
                Ok(false) => {}
                Ok(true) => return Err(ParkRefusal::OperationRunning),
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
        if !neutered(ParkCheck::Pushed) {
            match self.pushed_proof(session, &head, remote)? {
                PushedProof::Pushed => {}
                PushedProof::Unpushed => return Err(ParkRefusal::HeadUnpushed),
                PushedProof::Diverged => return Err(ParkRefusal::HeadDiverged),
            }
        }
        // In progress, stash, staged, unstaged and untracked: the
        // abandonment rule, which also holds the tips against the remote.
        self.abandonment_safety_check(session).map_err(|reason| {
            use crate::abandonment_safety::UnsafeReason;
            match reason {
                UnsafeReason::InProgress => ParkRefusal::InProgress,
                UnsafeReason::Stash => ParkRefusal::Stash,
                UnsafeReason::Staged | UnsafeReason::Unstaged => ParkRefusal::Dirty,
                UnsafeReason::Untracked => ParkRefusal::Untracked,
                UnsafeReason::HeadNotContained | UnsafeReason::BranchNotContained => {
                    ParkRefusal::HeadUnpushed
                }
                UnsafeReason::Unreadable => not_examined("safety_check_unreadable", &""),
                UnsafeReason::NotExamined => not_examined("safety_check_not_examined", &""),
            }
        })?;
        self.ignored_content_proof(&worktree)?;
        Ok(ParkPlan { head, worktree })
    }

    /// The pass's one remote listing: `ls-remote --heads origin`, bounded by
    /// [`PARK_REMOTE_BATCH_BUDGET`] and not by the pass's deadline.
    pub(crate) fn park_remote_listing(&self) -> RemoteHeads {
        let _span = crate::phase_telemetry::span("checkout_park_remote_batch");
        match self
            .repo_handle()
            .remote_branch_heads("origin", PARK_REMOTE_BATCH_BUDGET)
        {
            Some(heads) => {
                crate::phase_telemetry::add("checkout_park_remote_batch_ok", Duration::ZERO);
                RemoteHeads::Listed(heads)
            }
            None => {
                crate::phase_telemetry::add("checkout_park_remote_batch_failed", Duration::ZERO);
                RemoteHeads::Failed
            }
        }
    }

    /// Under the claim: the remote holds the session branch at the judged
    /// commit right now (one single-ref `ls-remote`: the batch listing's
    /// proof made fresh at the moment of the move).
    fn remote_unchanged_since_listing(
        &self,
        session: &Session,
        head: &str,
    ) -> Result<(), ParkRefusal> {
        if neutered(ParkCheck::ClaimRemoteRecheck) {
            return Ok(());
        }
        let destination = format!("refs/heads/{}", session.branch);
        let tip = {
            let _span = crate::phase_telemetry::span("checkout_park_remote");
            self.repo_handle()
                .remote_ref_oids("origin", std::slice::from_ref(&destination))
                .map_err(|error| not_examined("claim_ls_remote", &error))?
                .remove(&destination)
                .flatten()
        };
        if tip.as_deref() == Some(head) {
            Ok(())
        } else {
            Err(ParkRefusal::Changed)
        }
    }

    /// The checkout's HEAD, the session branch and the branch as the remote
    /// holds it (from the pass's listing) are one commit.
    fn pushed_proof(
        &self,
        session: &Session,
        head: &str,
        remote: &RemoteHeads,
    ) -> Result<PushedProof, ParkRefusal> {
        let repo = self.repo_handle();
        let branch_tip = repo.resolve_ref(&format!("refs/heads/{}", session.branch));
        if branch_tip.as_deref() != Some(head) {
            return Ok(PushedProof::Unpushed);
        }
        let remote_tip = match remote {
            RemoteHeads::Listed(heads) => heads.get(&session.branch).cloned(),
            RemoteHeads::Failed => {
                return Err(not_examined(
                    "ls_remote_batch",
                    &"the pass's remote listing failed",
                ));
            }
        };
        Ok(match remote_tip {
            None => PushedProof::Unpushed,
            Some(remote) if remote == head => PushedProof::Pushed,
            // The local branch is ahead of the remote: not pushed.
            Some(remote) if matches!(repo.is_ancestor_checked(&remote, head), Ok(true)) => {
                PushedProof::Unpushed
            }
            Some(_) => PushedProof::Diverged,
        })
    }

    /// Every ignored path is catalogued regenerable output (the ignored half
    /// of a closed checkout's proof 3).
    fn ignored_content_proof(&self, worktree: &Path) -> Result<(), ParkRefusal> {
        if neutered(ParkCheck::Ignored) {
            return Ok(());
        }
        let policy = crate::auto_cleanup::AutoCleanupPolicy::load(self.main_root())
            .map_err(|error| not_examined("ignored_policy", &error))?;
        match crate::auto_cleanup::ignored_content_reason(worktree, &policy) {
            Ok(None) => Ok(()),
            Ok(Some(_)) => Err(ParkRefusal::IgnoredNotRegenerable),
            Err(error) => Err(not_examined("ignored_scan", &error)),
        }
    }

    /// The closed checkout's whole proof 3 once more, under the claim:
    /// nothing was written since the judgement.
    fn unchanged_since_judgement(
        &self,
        session: &Session,
        worktree: &Path,
    ) -> Result<(), ParkRefusal> {
        let policy = crate::auto_cleanup::AutoCleanupPolicy::load(self.main_root())
            .map_err(|error| not_examined("claim_policy", &error))?;
        match crate::auto_cleanup::unclean_reason(
            worktree,
            Some(session.branch.as_str()),
            self.main_root(),
            &policy,
        ) {
            Ok(None) => Ok(()),
            Ok(Some(_)) => Err(ParkRefusal::Changed),
            Err(error) => Err(not_examined("claim_recheck", &error)),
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
        let _checkout_lock =
            match crate::file_lock::artifact_use::try_artifact_use_reclaimer_past_exited_producers(
                self.main_root(),
                worktree,
            ) {
                Ok((crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(lock), _)) => {
                    lock
                }
                Ok((crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(_), _))
                | Err(_) => return Err(ParkRefusal::CheckoutBusy),
            };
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
        // The same commit still, and still nothing but regenerable output.
        let head_now = crate::git::GitRepo::discover(worktree)
            .ok()
            .and_then(|checkout| checkout.head_commit().ok());
        if head_now.as_deref() != Some(plan.head.as_str()) {
            return Err(ParkRefusal::Changed);
        }
        self.remote_unchanged_since_listing(session, &plan.head)?;
        self.unchanged_since_judgement(session, worktree)?;
        let record = ParkedCheckout {
            branch: session.branch.clone(),
            head: plan.head.clone(),
            path: session.worktree_path.clone(),
            parked_at_ms: crate::clock::epoch_ms(),
        };
        let id = session.id;
        crate::warn_unrecorded(
            "record the parked checkout",
            self.update_meta_json(
                CHECKOUT_PARKED_KEY,
                |stored: &mut BTreeMap<i64, ParkedCheckout>| {
                    stored.insert(id, record.clone());
                    while stored.len() > PARK_MEMO_MAX {
                        stored.pop_first();
                    }
                },
            ),
        );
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
        let note = format!(
            "The checkout of session {id} was parked: its work is on the remote branch {} at {}, \
             and the folder was freed. `{}` (or any push, submit, exec or other command that writes \
             in it) recreates it at {}; `finish` closes the session without it.",
            session.branch,
            plan.head,
            self.parked_restore_command(id),
            session.worktree_path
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
    use crate::abandonment_safety::{SafetyCheck, neuter_all_for_test};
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
        let remote = broker.park_remote_listing();
        broker.park_verdict(
            &session,
            &mut run,
            &mut table,
            &remote,
            far,
            crate::clock::epoch_ms(),
        )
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
        neuters: (Vec<ParkCheck>, Vec<SafetyCheck>),
    }

    fn cases(broker: &mut crate::Broker) -> (i64, Vec<Case>) {
        let (clean, _) = pushed(broker, "clean");
        let mut cases = Vec::new();
        let mut add = |refusal, session: &crate::Session, park, safety| {
            cases.push(Case {
                refusal,
                session: session.id,
                neuters: (park, safety),
            });
        };

        let (dirty, tree) = pushed(broker, "dirty");
        std::fs::write(tree.join("base.txt"), "changed\n").unwrap();
        add(
            ParkRefusal::Dirty,
            &dirty,
            vec![],
            vec![SafetyCheck::Staged, SafetyCheck::Unstaged],
        );

        let (untracked, tree) = pushed(broker, "untracked");
        std::fs::write(tree.join("notes.txt"), "notes\n").unwrap();
        add(
            ParkRefusal::Untracked,
            &untracked,
            vec![],
            vec![SafetyCheck::Untracked],
        );

        let (stash, tree) = pushed(broker, "stash");
        std::fs::write(tree.join("base.txt"), "stashed\n").unwrap();
        git(&tree, &["stash"]);
        add(ParkRefusal::Stash, &stash, vec![], vec![SafetyCheck::Stash]);

        let (progress, tree) = pushed(broker, "in progress");
        let git_dir = PathBuf::from(git(&tree, &["rev-parse", "--absolute-git-dir"]).trim());
        std::fs::write(git_dir.join("MERGE_HEAD"), "0".repeat(40)).unwrap();
        add(
            ParkRefusal::InProgress,
            &progress,
            vec![],
            vec![SafetyCheck::InProgress],
        );

        let (unpushed, tree) = pushed(broker, "unpushed");
        std::fs::write(tree.join("more.txt"), "more\n").unwrap();
        git(&tree, &["add", "more.txt"]);
        git(&tree, &["commit", "-qm", "local only"]);
        add(
            ParkRefusal::HeadUnpushed,
            &unpushed,
            vec![ParkCheck::Pushed],
            vec![SafetyCheck::HeadContained, SafetyCheck::BranchContained],
        );

        let (diverged, tree) = pushed(broker, "diverged");
        std::fs::write(tree.join("more.txt"), "remote side\n").unwrap();
        git(&tree, &["add", "more.txt"]);
        git(&tree, &["commit", "-qm", "remote side"]);
        let root = broker.main_root().to_path_buf();
        aethyme_testkit::push_branch(&root, &diverged.branch);
        git(&tree, &["reset", "-q", "--hard", "HEAD~1"]);
        std::fs::write(tree.join("more.txt"), "local side\n").unwrap();
        git(&tree, &["add", "more.txt"]);
        git(&tree, &["commit", "-qm", "local side"]);
        add(
            ParkRefusal::HeadDiverged,
            &diverged,
            vec![ParkCheck::Pushed],
            vec![SafetyCheck::HeadContained, SafetyCheck::BranchContained],
        );

        let (ignored, tree) = pushed(broker, "ignored");
        std::fs::write(tree.join("secrets.local"), "token\n").unwrap();
        add(
            ParkRefusal::IgnoredNotRegenerable,
            &ignored,
            vec![ParkCheck::Ignored],
            vec![],
        );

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
            vec![],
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
            vec![],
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
            vec![],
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
        add(
            ParkRefusal::NotStale,
            &fresh,
            vec![ParkCheck::Stale],
            vec![],
        );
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
            neuter_for_test(&broken.neuters.0);
            neuter_all_for_test(&broken.neuters.1);
            for case in &cases {
                let verdict = judge(&broker, case.session);
                // Unpushed and diverged heads are one precondition.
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
            neuter_all_for_test(&[]);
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
        assert!(again.skipped_backoff >= 6, "{again:#?}");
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

    /// Finder metadata and a directory the repository declares in
    /// `[cleanup] regenerable` do not keep a checkout from parking; the same
    /// directory undeclared does.
    #[test]
    fn ds_store_and_a_declared_regenerable_directory_do_not_block_parking() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = stale_pushed(&mut broker, "ignored but disposable");
        std::fs::write(worktree.join(".DS_Store"), "finder\n").unwrap();
        std::fs::create_dir_all(worktree.join(".aeptus-cache")).unwrap();
        std::fs::write(worktree.join(".aeptus-cache/entry"), "cache\n").unwrap();
        assert_eq!(
            judge(&broker, session.id).unwrap_err(),
            ParkRefusal::IgnoredNotRegenerable
        );
        std::fs::write(
            broker.main_root().join(".aethyme/config.toml"),
            "[cleanup]\nregenerable = [\".aeptus-cache\"]\n",
        )
        .unwrap();
        assert!(
            judge(&broker, session.id).is_ok(),
            "{:?}",
            judge(&broker, session.id)
        );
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
        let plan = judge(&broker, session.id).expect("parkable");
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
        let (session, _worktree) = stale_pushed(&mut broker, "no remote");
        git(
            broker.main_root(),
            &["remote", "set-url", "origin", "/nonexistent/remote.git"],
        );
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
        assert_eq!(cause["ls_remote_batch"]["count"], 1, "{cause}");
        assert!(cause["ls_remote_batch"]["sample"].as_str().is_some());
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
        let mut table = None;
        let plan = broker
            .park_verdict(
                &session,
                &mut run,
                &mut table,
                &broker.park_remote_listing(),
                far,
                crate::clock::epoch_ms(),
            )
            .expect("parkable");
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

    /// One listing judges every candidate: two parkable sessions park from a
    /// single `ls-remote --heads`.
    #[test]
    fn candidates_are_judged_from_one_listing() {
        let (_owner, _storage, mut broker) = fixture();
        let (first, first_tree) = stale_pushed(&mut broker, "batch one");
        let (second, second_tree) = stale_pushed(&mut broker, "batch two");
        for id in [first.id, second.id] {
            let session = broker.store_ref().session(id).unwrap();
            make_stale(&mut broker, &session);
        }
        let before = crate::git::test_remote_queries();
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let report = pass(&mut broker);
        drop(installed);
        assert_eq!(report.parked, 2, "{report:#?}");
        assert_eq!(
            crate::git::test_remote_queries() - before,
            1,
            "one branch listing for the whole pass"
        );
        assert!(!first_tree.exists() && !second_tree.exists());
        let counters = recorder.totals().1;
        assert_eq!(counters.get("checkout_park_remote_batch_ok"), Some(&1));
        assert_eq!(counters.get("checkout_park_remote_batch_failed"), None);
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A failed listing refuses every candidate that reaches its pushed
    /// proof as `not_examined` (cause `ls_remote_batch`) and makes no
    /// per-candidate remote call.
    #[test]
    fn a_failed_listing_refuses_every_candidate_without_per_candidate_calls() {
        let (_owner, _storage, mut broker) = fixture();
        let (a, a_tree) = stale_pushed(&mut broker, "failed one");
        let (b, b_tree) = stale_pushed(&mut broker, "failed two");
        for id in [a.id, b.id] {
            let session = broker.store_ref().session(id).unwrap();
            make_stale(&mut broker, &session);
        }
        git(
            broker.main_root(),
            &["remote", "set-url", "origin", "/nonexistent/remote.git"],
        );
        let before = crate::git::test_remote_queries();
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let report = pass(&mut broker);
        drop(installed);
        assert_eq!(report.parked, 0, "{report:#?}");
        assert_eq!(report.refused.get("not_examined"), Some(&2), "{report:#?}");
        assert_eq!(crate::git::test_remote_queries() - before, 1);
        let counters = recorder.totals().1;
        assert_eq!(counters.get("checkout_park_remote_batch_failed"), Some(&1));
        assert!(a_tree.exists() && b_tree.exists());
        let attached = recorder.attachments();
        assert_eq!(
            attached["checkout_park_not_examined_cause"]["ls_remote_batch"]["count"],
            2
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// The batch listing is old by the time of the move. A judged session
    /// whose remote branch then moves on: returns the session, its
    /// checkout and a plan made from a listing taken before the move.
    fn judged_then_remote_moved(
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
        let mut run = broker
            .begin_checkout_retirement_run(far)
            .unwrap()
            .expect("open paths resolve");
        let mut table = None;
        let plan = broker
            .park_verdict(
                &session,
                &mut run,
                &mut table,
                &broker.park_remote_listing(),
                far,
                crate::clock::epoch_ms(),
            )
            .expect("parkable from the listing");
        let remote_dir = git(
            broker.main_root(),
            &["config", "--get", "remote.origin.url"],
        )
        .trim()
        .to_string();
        let moved = git(
            &worktree,
            &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "moved"],
        )
        .trim()
        .to_string();
        git(
            Path::new(&remote_dir),
            &["fetch", "-q", worktree.to_str().unwrap(), &moved],
        );
        git(
            Path::new(&remote_dir),
            &[
                "update-ref",
                &format!("refs/heads/{}", session.branch),
                &moved,
            ],
        );
        (session, worktree, plan, run)
    }

    /// The single-ref re-check under the claim catches a branch that moved
    /// on the remote after the batch listing.
    #[test]
    fn the_claim_recheck_catches_a_branch_that_moved_after_the_listing() {
        let (_owner, _storage, mut broker) = fixture();
        let _lane = super::super::retire::RetirementLaneScope::enter();
        let (session, worktree, plan, mut run) = judged_then_remote_moved(&mut broker, "moved");
        let far = Instant::now() + Duration::from_secs(600);
        let refused = broker.park_move(&session, &plan, &mut run, far);
        assert_eq!(refused, Err(ParkRefusal::Changed));
        assert!(worktree.exists());
        assert!(broker.parked_checkout(session.id).is_none());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// Without the re-check (the old batch-only proof) the same checkout
    /// parks against a remote branch that no longer holds its commit.
    #[test]
    fn without_the_claim_recheck_a_moved_branch_would_park() {
        let (_owner, _storage, mut broker) = fixture();
        let _lane = super::super::retire::RetirementLaneScope::enter();
        let (session, worktree, plan, mut run) =
            judged_then_remote_moved(&mut broker, "moved neutered");
        let far = Instant::now() + Duration::from_secs(600);
        neuter_for_test(&[ParkCheck::ClaimRemoteRecheck]);
        let outcome = broker.park_move(&session, &plan, &mut run, far);
        neuter_for_test(&[]);
        assert_eq!(outcome, Ok(()));
        assert!(!worktree.exists());
        assert!(broker.parked_checkout(session.id).is_some());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }
}
